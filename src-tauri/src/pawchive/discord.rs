//! Discord servers, as Kemono keeps them. The app has them as creators: a
//! server is the creator, a channel is a tag of the posts, and a message with
//! a file or a link is a post. (Chat without either is left out.)
//!
//! The site gives a channel oldest message first, 150 at a time, and no
//! message by itself. Here the channels come one after the other, each newest
//! first.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::jobs::plan::escape_html;

use super::client::{read_posts, ApiError, PawchiveClient, PostsPage};
use super::normalize::normalize_creator_on;
use super::types::{usable_id, ChannelName, Creator, Post, RawProfile};
use super::urls::{api, split_service, PAGE_SIZE};

/// Messages in one answer of the site.
const MESSAGES: u64 = 150;
/// How long an answer counts: whoever looks at a server opens its messages
/// next, and each is found in the pages of its channel.
const KEPT_FOR: Duration = Duration::from_secs(5 * 60);
const MOST_KEPT: usize = 8;
const LONGEST_TITLE: usize = 100;

pub type Answers = Vec<(Instant, String, Arc<Value>)>;

pub fn is_discord(service: &str) -> bool {
    split_service(service).1 == "discord"
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Channel {
    id: String,
    name: String,
    /// How many messages it has, about.
    #[serde(default)]
    post_count: u64,
}

impl Channel {
    /// Whether a tag means this channel: links have its id, people its name.
    fn is(&self, tag: &str) -> bool {
        self.id == tag || self.name.to_lowercase() == tag.to_lowercase()
    }

    /// Where its last page of messages starts.
    fn last(&self) -> u64 {
        self.post_count / MESSAGES * MESSAGES
    }

    /// How many pages of posts it makes: the first has its two newest pages
    /// of messages, as the very last one may have only a few or none. (The
    /// watchlist looks at nothing else.)
    fn pages(&self) -> u64 {
        (self.post_count / MESSAGES).max(1)
    }

    /// Where the messages of one of these pages start, newest first.
    fn starts(&self, page: u64) -> Vec<u64> {
        let first = self.last().saturating_sub((page + 1) * MESSAGES);
        if page == 0 && self.last() > 0 {
            vec![self.last(), first]
        } else {
            vec![first]
        }
    }
}

/// The channels of a server that have something in them. Each has a name of
/// its own: those that share one get their id added.
fn channels_of(server: &Value) -> Vec<Channel> {
    let channels = server["channels"].as_array().into_iter().flatten();
    let mut channels: Vec<Channel> = channels
        .filter_map(|c| Channel::deserialize(c).ok())
        .filter(|c| usable_id(&c.id) && c.post_count > 0)
        .collect();
    let names: Vec<String> = channels.iter().map(|c| c.name.to_lowercase()).collect();
    for (channel, name) in channels.iter_mut().zip(&names) {
        if names.iter().filter(|n| *n == name).count() > 1 {
            channel.name = format!("{} ({})", channel.name, channel.id);
        }
    }
    channels
}

/// Discord's ids grow with the time. (Not a number: older than all.)
fn age(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}

/// What someone wrote, as the text of a post.
fn html_of(text: &str) -> String {
    static URL_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^\s<>"')\]|*]+"#).unwrap());
    // (Addresses are found before anything is escaped: people write them in
    // <these> to have no preview.)
    let text = text.trim();
    let mut linked = String::new();
    let mut at = 0;
    for url in URL_RE.find_iter(text) {
        let address = escape_html(url.as_str());
        linked += &escape_html(&text[at..url.start()]);
        linked += &format!(r#"<a href="{address}">{address}</a>"#);
        at = url.end();
    }
    linked += &escape_html(&text[at..]);
    match linked.replace('\n', "<br>") {
        html if html.is_empty() => html,
        html => format!("<p>{html}</p>"),
    }
}

/// The first line that says something, else the channel.
fn title_of(text: &str, channel: &str) -> String {
    let line = text
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "*_#>`~|".contains(c)))
        .find(|l| !l.is_empty() && !l.starts_with("http") && !l.starts_with('<'));
    let title = line.unwrap_or(channel);
    if title.chars().count() > LONGEST_TITLE {
        let short: String = title.chars().take(LONGEST_TITLE).collect();
        format!("{}...", short.trim_end())
    } else {
        title.to_string()
    }
}

/// A message in the shape of a post, when it has something to save.
fn post_of(message: &Value, server: &str, channel: &Channel) -> Option<Value> {
    let text = |of: &Value, name: &str| of[name].as_str().unwrap_or_default().to_string();
    let id = text(message, "id");
    let content = text(message, "content");
    let files = message["attachments"].as_array();
    // (Discord shows a linked page as an embed: the link itself is enough.)
    let embeds = message["embeds"].as_array().into_iter().flatten();
    let embed = embeds
        .map(|e| json!({ "url": text(e, "url"), "title": text(e, "title") }))
        .find(|e| e["url"] != "" && !content.contains(e["url"].as_str().unwrap_or_default()));
    if files.is_none_or(Vec::is_empty) && embed.is_none() && !content.contains("://") {
        return None;
    }
    Some(json!({
        "id": format!("{}-{id}", channel.id),
        "user": server,
        "service": "discord",
        "title": title_of(&content, &channel.name),
        "content": html_of(&content),
        "added": message["added"],
        "published": message["published"],
        "edited": message["edited"],
        "attachments": files,
        "tags": [channel.name],
        "embed": embed,
    }))
}

impl PawchiveClient {
    /// An answer of the site, or the one it gave a moment ago.
    async fn kept(&self, url: &str, cancel: &CancellationToken) -> Result<Arc<Value>, ApiError> {
        let old = {
            let mut answers = self.answers.lock();
            answers.retain(|(at, ..)| at.elapsed() < KEPT_FOR);
            let same = answers.iter().find(|(_, of, _)| of == url);
            same.map(|(.., answer)| Arc::clone(answer))
        };
        if let Some(answer) = old {
            return Ok(answer);
        }
        let answer: Arc<Value> = Arc::new(self.json(url, cancel).await?);
        let mut answers = self.answers.lock();
        if answers.len() >= MOST_KEPT {
            answers.remove(0);
        }
        answers.push((Instant::now(), url.to_string(), Arc::clone(&answer)));
        Ok(answer)
    }

    async fn channels(
        &self,
        service: &str,
        server: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Channel>, ApiError> {
        let url = api::discord_server(service, server);
        Ok(channels_of(&*self.kept(&url, cancel).await?))
    }

    async fn messages(
        &self,
        service: &str,
        channel: &Channel,
        from: u64,
        cancel: &CancellationToken,
    ) -> Result<Arc<Value>, ApiError> {
        let url = api::discord_channel(service, &channel.id, from);
        self.kept(&url, cancel).await
    }

    pub(super) async fn get_server(
        &self,
        service: &str,
        server: &str,
        cancel: &CancellationToken,
    ) -> Result<Creator, ApiError> {
        let url = api::discord_server(service, server);
        let answer = self.kept(&url, cancel).await?;
        let raw = RawProfile {
            id: server.to_string(),
            name: answer["name"].as_str().map(str::to_string),
            service: "discord".into(),
            public_id: None,
            updated: Some(answer["updated"].clone()),
            // (It counts all of the chat.)
            post_count: None,
        };
        let mut creator = normalize_creator_on(split_service(service).0, raw);
        let names = channels_of(&answer).into_iter().map(|c| ChannelName {
            id: c.id,
            name: c.name,
        });
        creator.channels = names.collect();
        Ok(creator)
    }

    /// One page of messages for each page of posts the app asks for.
    pub(super) async fn get_server_page(
        &self,
        service: &str,
        server: &str,
        offset: u32,
        query: Option<&str>,
        tag: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<PostsPage, ApiError> {
        let mut channels = self.channels(service, server, cancel).await?;
        channels.retain(|c| tag.is_none_or(|tag| c.is(tag)));
        if tag.is_some() && channels.is_empty() {
            return Err(ApiError::Status {
                status: 404,
                url: api::discord_server(service, server),
            });
        }
        let mut skip = u64::from(offset / PAGE_SIZE);
        let mut left = channels.iter().map(Channel::pages).sum::<u64>();
        let mut page = read_posts(split_service(service).0, Vec::new());
        for channel in &channels {
            let pages = channel.pages();
            if skip >= pages {
                skip -= pages;
                left -= pages;
                continue;
            }
            let mut starts = channel.starts(skip);
            if skip == 0 {
                // The site counts now and then: a last page that is full has
                // newer ones after it.
                let mut from = channel.last();
                while starts.len() < MOST_KEPT
                    && self
                        .messages(service, channel, from, cancel)
                        .await?
                        .as_array()
                        .is_some_and(|m| m.len() as u64 >= MESSAGES)
                {
                    from += MESSAGES;
                    starts.insert(0, from);
                }
            }
            let mut posts = Vec::new();
            for from in starts {
                let answer = self.messages(service, channel, from, cancel).await?;
                let messages = answer.as_array().into_iter().flatten().rev();
                posts.extend(messages.filter_map(|m| post_of(m, server, channel)));
            }
            page = read_posts(split_service(service).0, posts);
            // The site has no search in chats.
            if let Some(query) = query.map(str::to_lowercase) {
                let has = |text: &str| text.to_lowercase().contains(&query);
                page.posts
                    .retain(|p| has(&p.content_html) || p.files.iter().any(|f| has(&f.name)));
            }
            page.more = Some(left > skip + 1);
            break;
        }
        Ok(page)
    }

    /// A message, looked for in the pages of its channel.
    pub(super) async fn get_message(
        &self,
        service: &str,
        server: &str,
        post: &str,
        cancel: &CancellationToken,
    ) -> Result<Post, ApiError> {
        let gone = || ApiError::Status {
            status: 404,
            url: api::post(service, server, post),
        };
        let (channel, id) = post.split_once('-').ok_or_else(gone)?;
        let channels = self.channels(service, server, cancel).await?;
        let channel = channels.iter().find(|c| c.id == channel).ok_or_else(gone)?;
        let (mut low, mut high) = (0, channel.last() / MESSAGES + 1);
        while low < high {
            let middle = (low + high) / 2;
            let answer = self
                .messages(service, channel, middle * MESSAGES, cancel)
                .await?;
            let ids = || (answer.as_array().into_iter().flatten()).filter_map(|m| m["id"].as_str());
            match (ids().next(), ids().next_back()) {
                (Some(first), _) if age(id) < age(first) => high = middle,
                (_, Some(last)) if age(id) > age(last) => low = middle + 1,
                (None, _) => high = middle,
                _ => {
                    let messages = answer.as_array().into_iter().flatten();
                    let found = messages.filter(|m| m["id"] == id);
                    let posts = found.filter_map(|m| post_of(m, server, channel)).collect();
                    let page = read_posts(split_service(service).0, posts);
                    return page.posts.into_iter().next().ok_or_else(gone);
                }
            }
        }
        Err(gone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::limiter::SiteLimiter;
    use wiremock::matchers::{path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const SERVICE: &str = "discord@kemono";

    fn message(id: u64, content: &str, file: Option<&str>) -> Value {
        let files = file.map(|name| json!({ "name": name, "path": format!("/aa/bb/{id}.png") }));
        json!({
            "id": id.to_string(), "content": content, "embeds": [],
            "published": format!("2026-01-01T00:00:{:02}", id % 60),
            "added": "2026-02-02T00:00:00", "edited": null,
            "attachments": files.into_iter().collect::<Vec<_>>(),
        })
    }

    /// A server with a channel of three pages, the last one empty (the site
    /// does not count exactly), and one of a single page.
    async fn site() -> (MockServer, PawchiveClient, CancellationToken) {
        let server = MockServer::start().await;
        let client = PawchiveClient::new(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            SiteLimiter::new(5, Duration::ZERO),
        )
        .with_origin_override(server.uri());
        client.configure(0, Duration::ZERO);
        let info = json!({
            "id": "9", "name": "Cat's den", "updated": "2026-03-10T00:40:10",
            "channels": [
                { "id": "11", "name": "art", "post_count": 300 },
                { "id": "12", "name": "Sketches", "post_count": 2 },
                { "id": "13", "name": "rules", "post_count": 0 },
                { "id": "14", "name": "broken", "post_count": 1 },
                { "id": "no/id", "name": "odd", "post_count": 5 },
                { "name": "without an id" },
            ],
        });
        answers(&server, "/api/v1/discord/server/9", None, info).await;
        let page = |from: u64, notes: &[u64]| -> Value {
            let one = |id| message(id, "art", notes.contains(&id).then_some("a.png"));
            (from..from + 150).map(one).collect()
        };
        for (from, body) in [
            ("0", page(1000, &[1000, 1100])),
            ("150", page(1200, &[1210])),
            ("300", json!([])),
        ] {
            answers(&server, "/api/v1/discord/channel/11", Some(from), body).await;
        }
        let sketches = json!([
            message(2001, "Set: https://mega.nz/folder/abc#key", None),
            message(2002, "for later", Some("Cat.png")),
        ]);
        answers(&server, "/api/v1/discord/channel/12", Some("0"), sketches).await;
        (server, client, CancellationToken::new())
    }

    async fn answers(server: &MockServer, at: &str, from: Option<&str>, body: Value) {
        let mut mock = Mock::given(path(at));
        if let Some(from) = from {
            mock = mock.and(query_param("o", from));
        }
        mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_server_is_a_creator_with_channels() {
        let (_server, client, cancel) = site().await;
        let creator = client.get_creator(SERVICE, "9", &cancel).await.unwrap();
        assert_eq!(creator.name, "Cat's den");
        assert_eq!(creator.service, SERVICE);
        assert_eq!(creator.url, "https://kemono.cr/discord/server/9");
        assert_eq!(creator.post_count, None);
        let names: Vec<_> = creator.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["art", "Sketches", "broken"]);
        assert_eq!(creator.channels[0].id, "11");
        // The site has none of these for a server, and is not asked.
        assert!(client
            .get_linked(SERVICE, "9", &cancel)
            .await
            .unwrap()
            .is_empty());
        let notes = client.get_announcements(SERVICE, "9", &cancel).await;
        assert!(notes.unwrap().is_empty());
        let comments = client.get_comments(SERVICE, "9", "11-1000", &cancel).await;
        assert!(comments.unwrap().is_empty());
        let older = client.get_older(SERVICE, "9", "11-1000", &cancel).await;
        assert!(older.unwrap().is_empty());
        let none = client.get_creator(SERVICE, "8", &cancel).await;
        assert!(none.unwrap_err().not_found());
    }

    #[tokio::test]
    async fn older_messages_that_cannot_be_read_are_an_error() {
        let (server, client, cancel) = site().await;
        let page =
            |offset| client.get_creator_page(SERVICE, "9", offset, None, Some("11"), &cancel);
        assert!(page(0).await.is_ok());
        server.reset().await;
        assert!(page(50).await.is_err());
    }

    #[tokio::test]
    async fn the_channels_come_one_after_the_other_newest_first() {
        let (server, client, cancel) = site().await;
        let page = |offset: u32, query: Option<&'static str>, tag: Option<&'static str>| {
            let (client, cancel) = (&client, &cancel);
            async move {
                let page = client
                    .get_creator_page(SERVICE, "9", offset, query, tag, cancel)
                    .await?;
                let ids: Vec<String> = page.posts.iter().map(|p| p.id.clone()).collect();
                Ok::<_, ApiError>((ids.join(" "), page.full()))
            }
        };
        let all = |ids: &str, full| Ok((ids.to_string(), full));
        assert_eq!(page(0, None, None).await, all("11-1210", true));
        assert_eq!(page(50, None, None).await, all("11-1100 11-1000", true));
        assert_eq!(page(100, None, None).await, all("12-2002 12-2001", true));
        assert!(page(150, None, None).await.unwrap_err().not_found());
        assert_eq!(page(200, None, None).await, all("", false));
        // One channel, by its name or its id.
        assert_eq!(
            page(0, None, Some("sketches")).await,
            all("12-2002 12-2001", false)
        );
        assert_eq!(
            page(50, None, Some("11")).await,
            all("11-1100 11-1000", false)
        );
        assert!(page(0, None, Some("gone")).await.unwrap_err().not_found());
        // A search looks at texts and file names.
        assert_eq!(
            page(0, Some("cat"), Some("12")).await,
            all("12-2002", false)
        );
        assert_eq!(
            page(0, Some("MEGA"), Some("12")).await,
            all("12-2001", false)
        );
        // Each page was asked for once.
        let asked = server.received_requests().await.unwrap();
        assert_eq!(asked.len(), 6);
        assert!(page_of_unknown(&client, &cancel).await.not_found());
    }

    async fn page_of_unknown(client: &PawchiveClient, cancel: &CancellationToken) -> ApiError {
        let page = client.get_creator_page(SERVICE, "8", 0, None, None, cancel);
        page.await.unwrap_err()
    }

    #[tokio::test]
    async fn a_message_is_found_in_its_channel() {
        let (_server, client, cancel) = site().await;
        for id in ["11-1000", "11-1100", "11-1210", "12-2002"] {
            let post = client.get_post(SERVICE, "9", id, &cancel).await.unwrap();
            assert_eq!(post.id, id);
            let (channel, message) = id.split_once('-').unwrap();
            let url = format!("https://kemono.cr/discord/server/9/{channel}#{message}");
            assert_eq!(post.url, url);
        }
        let post = client
            .get_post(SERVICE, "9", "12-2001", &cancel)
            .await
            .unwrap();
        assert_eq!(post.links, ["https://mega.nz/folder/abc#key"]);
        assert_eq!(
            (post.title.as_str(), &post.tags[0]),
            (
                "Set: https://mega.nz/folder/abc#key",
                &"Sketches".to_string()
            )
        );
        for id in [
            "11", "77-1", "11-1", "11-1001", "11-1180", "11-9999", "14-1", "12-x",
        ] {
            let gone = client.get_post(SERVICE, "9", id, &cancel).await;
            assert!(gone.unwrap_err().not_found(), "{id}");
        }
        let gone = client.get_post(SERVICE, "8", "11-1000", &cancel).await;
        assert!(gone.unwrap_err().not_found());
    }

    /// The number of messages the site tells is older than its newest ones.
    #[tokio::test]
    async fn messages_the_site_has_not_counted_yet_are_found() {
        let (server, client, cancel) = site().await;
        let info = json!({ "name": "den", "channels": [
            { "id": "20", "name": "busy", "post_count": 10 },
        ]});
        answers(&server, "/api/v1/discord/server/10", None, info).await;
        let full: Value = (1..=150).map(|id| message(id, "chat", None)).collect();
        let new = json!([message(151, "new", Some("a.png"))]);
        for (from, body) in [("0", full), ("150", new)] {
            answers(&server, "/api/v1/discord/channel/20", Some(from), body).await;
        }
        let page = client.get_creator_page(SERVICE, "10", 0, None, None, &cancel);
        let ids: Vec<_> = page
            .await
            .unwrap()
            .posts
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, ["20-151"]);
    }

    #[test]
    fn the_newest_messages_are_on_the_first_page() {
        let starts = |post_count: u64| -> Vec<Vec<u64>> {
            let channel = Channel {
                id: "1".into(),
                name: "a".into(),
                post_count,
            };
            (0..channel.pages()).map(|n| channel.starts(n)).collect()
        };
        assert_eq!(starts(140), [[0]]);
        assert_eq!(starts(160), [[150, 0]]);
        assert_eq!(starts(460), [vec![450, 300], vec![150], vec![0]]);
    }

    #[test]
    fn channels_that_share_a_name_are_told_apart() {
        let channel = |id: &str, name: &str| json!({ "id": id, "name": name, "post_count": 1 });
        let server = json!({ "channels": [
            channel("1", "General"), channel("2", "art"), channel("3", "general"),
        ]});
        let names: Vec<_> = channels_of(&server).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["General (1)", "art", "general (3)"]);
    }

    #[test]
    fn says_what_a_message_is_about() {
        let title = |text: &str| title_of(text, "art");
        assert_eq!(title("\n**New set!**\nmore"), "New set!");
        assert_eq!(title("https://x.y\n<@123>"), "art");
        assert_eq!(title(&"ab ".repeat(60)).chars().count(), 103);
        assert_eq!(html_of(" "), "");
        assert_eq!(
            html_of("a <b>\nsee https://x.y/?a=1&b=2"),
            r#"<p>a &lt;b&gt;<br>see <a href="https://x.y/?a=1&amp;b=2">https://x.y/?a=1&amp;b=2</a></p>"#
        );
        // Written so that Discord shows no preview, hides it or shows it bold.
        for text in [
            "<https://x.y/#k>",
            "||https://x.y/#k||",
            "**https://x.y/#k**",
        ] {
            let html = html_of(text);
            assert!(
                html.contains(r##"<a href="https://x.y/#k">https://x.y/#k</a>"##),
                "{html}"
            );
        }
        // An embed counts when the text does not have its link already.
        let channel = Channel {
            id: "11".into(),
            name: "art".into(),
            post_count: 1,
        };
        let mut shown = message(1, "", None);
        assert_eq!(post_of(&shown, "9", &channel), None);
        shown["embeds"] = json!([{ "type": "rich" }, { "url": "https://x.y/z", "title": "Z" }]);
        let post = post_of(&shown, "9", &channel).unwrap();
        assert_eq!(post["embed"]["title"], "Z");
        shown["content"] = "https://x.y/z".into();
        assert_eq!(
            post_of(&shown, "9", &channel).unwrap()["embed"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn only_the_last_answers_are_kept() {
        let (server, client, cancel) = site().await;
        for n in 0..=MOST_KEPT {
            let at = format!("/api/v1/discord/server/x{n}");
            answers(&server, &at, None, json!({ "channels": [] })).await;
            let creator = client.get_creator(SERVICE, &format!("x{n}"), &cancel).await;
            assert_eq!(creator.unwrap().name, format!("x{n}"));
        }
        assert_eq!(client.answers.lock().len(), MOST_KEPT);
    }
}
