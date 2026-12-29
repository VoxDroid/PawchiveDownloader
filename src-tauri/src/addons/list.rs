//! The add-ons there are. The list is part of the app: nothing is asked of any
//! server to know what exists, and every file is pinned by size and hash.

/// One add-on: a single file of data.
#[derive(Debug, Clone, PartialEq)]
pub struct Addon {
    pub id: &'static str,
    pub version: u32,
    pub license: &'static str,
    /// The host named to the user.
    pub source: &'static str,
    /// The file's name on disk.
    pub file: &'static str,
    /// Pinned to one state of the source, never its newest.
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// Whether this system can use it.
    pub here: bool,
}

/// WD ViT tagger v3 by SmilingWolf.
pub const AI_TAGS: Addon = Addon {
    id: "ai-tags",
    version: 1,
    license: "Apache-2.0",
    source: "huggingface.co",
    file: "model.onnx",
    url: "https://huggingface.co/SmilingWolf/wd-vit-tagger-v3/resolve/7f6b584d0bd3f55c4531f14ba3d4761b2bccdc0f/model.onnx",
    size: 378_536_310,
    sha256: "35f23693620b668f4d53fd3c62bf65e40af739bc52c7eb0fbc49258b58d065b6",
    // Computers only: a phone has neither the room nor the strength for it.
    here: !cfg!(any(target_os = "android", target_os = "ios")),
};

/// Where the file is asked for. Only the app as people start it uses the
/// address in the list (`real`). With an origin of its own it asks there, and
/// anything else, a test above all, asks a port where nothing can answer.
pub fn address(addon: &Addon, origin: Option<&str>, real: bool) -> String {
    match origin {
        Some(origin) => {
            let origin = origin.trim_end_matches('/');
            format!("{origin}/addons/{}/{}", addon.id, addon.file)
        }
        None if real => addon.url.to_string(),
        None => format!("http://127.0.0.1:0/{}", addon.file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_pinned_to_one_state_of_its_source() {
        let Addon {
            url, sha256, size, ..
        } = AI_TAGS;
        let path = url.strip_prefix("https://huggingface.co/").unwrap();
        let commit = path.split('/').nth(3).unwrap();
        assert_eq!(commit.len(), 40, "a commit, not a branch: {commit}");
        assert!(commit.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(url.ends_with(&format!("/{}", AI_TAGS.file)));
        assert_eq!(sha256.len(), 64);
        assert!(sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(size, 378_536_310);
        assert_eq!(AI_TAGS.here, !cfg!(target_os = "android"));
    }

    #[test]
    fn only_the_app_itself_is_given_the_real_address() {
        assert_eq!(address(&AI_TAGS, None, true), AI_TAGS.url);
        let test = "http://127.0.0.1:5/addons/ai-tags/model.onnx";
        // An origin of its own wins, whatever else is said.
        for real in [false, true] {
            assert_eq!(address(&AI_TAGS, Some("http://127.0.0.1:5/"), real), test);
        }
        assert_eq!(
            address(&AI_TAGS, None, false),
            "http://127.0.0.1:0/model.onnx"
        );
    }
}
