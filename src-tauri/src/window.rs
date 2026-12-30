//! The size of the main window: the simplest layout is one small window, the
//! others use a full one. Changing the layout glides from one to the other.

/// Position and size in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The small window and the full one before anyone resized them (logical).
pub const SMALL: (f64, f64) = (420.0, 720.0);
pub const FULL: (f64, f64) = (1240.0, 800.0);
/// A window up to this wide (logical) counts as the small one.
const SMALL_UP_TO: f64 = 760.0;

/// The window at a new size around the same middle, within the screen.
pub fn fit(now: Rect, (w, h): (f64, f64), screen: Rect) -> Rect {
    let (w, h) = (w.min(screen.w), h.min(screen.h));
    let x = now.x + (now.w - w) / 2.0;
    let y = now.y + (now.h - h) / 2.0;
    Rect {
        x: x.clamp(screen.x, screen.x + screen.w - w),
        y: y.clamp(screen.y, screen.y + screen.h - h),
        w,
        h,
    }
}

/// Between two windows, `t` from 0 to 1: quick at first, then settling.
pub fn glide(from: Rect, to: Rect, t: f64) -> Rect {
    let e = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4);
    let mix = |a: f64, b: f64| (a + (b - a) * e).round();
    Rect {
        x: mix(from.x, to.x),
        y: mix(from.y, to.y),
        w: mix(from.w, to.w),
        h: mix(from.h, to.h),
    }
}

/// The smallest window, in the sizes the page is laid out in.
pub const SMALLEST: (f64, f64) = (380.0, 560.0);

/// The smallest window (logical) with everything shown `zoom` times as large:
/// as wide as the page needs, as high as before, and never more than the
/// screen has room for. Logical, so that the system keeps it right on a screen
/// with another scaling.
pub fn smallest(scale: f64, zoom: f64, screen: Rect) -> (f64, f64) {
    let (w, h) = SMALLEST;
    ((w * zoom).min(screen.w / scale), h.min(screen.h / scale))
}

/// The smallest size to give the window now, if any. `away` is a maximized or
/// minimized window: Windows takes it out of that when the size is set, so it
/// is left alone and `owed` it until it is a normal one again. `given` is what
/// it has.
pub fn due(
    given: &mut (f64, f64),
    owed: &mut bool,
    away: bool,
    want: (f64, f64),
) -> Option<(f64, f64)> {
    *owed = away;
    (!away && std::mem::replace(given, want) != want).then_some(want)
}

/// The window after everything in it became `by` times as large: it grows or
/// shrinks along, so that the same layout stays, within `smallest` (physical)
/// and the screen.
pub fn resized(now: Rect, by: f64, smallest: (f64, f64), screen: Rect) -> Rect {
    let w = (now.w * by).round().max(smallest.0);
    let h = (now.h * by).round().max(smallest.1);
    fit(now, (w, h), screen)
}

/// Whether a window takes its size anew: with another text size whenever that
/// is another one; at the start only when it is higher than its screen (one
/// stretched over two screens stays as it is).
pub fn moves(start: bool, now: Rect, next: Rect, screen: Rect) -> bool {
    (!start || now.h > screen.h) && (next.w, next.h) != (now.w, now.h)
}

/// Which size to take (logical), or None when the window already fits the
/// layout. `last_full` is the full window as it was left.
pub fn target(width: f64, small: bool, last_full: Option<(f64, f64)>) -> Option<(f64, f64)> {
    match (small, width <= SMALL_UP_TO) {
        (true, false) => Some(SMALL),
        (false, true) => Some(last_full.unwrap_or(FULL)),
        _ => None,
    }
}

#[cfg(desktop)]
mod desktop {
    use super::*;
    use parking_lot::Mutex;
    use std::time::{Duration, Instant};
    use tauri::{
        LogicalSize, Manager, PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, WindowEvent,
    };

    static LAST_FULL: Mutex<Option<(f64, f64)>> = Mutex::new(None);
    /// The smallest size the window has (the configured one at first), and
    /// whether it is owed another (see `due`).
    static SMALLEST_GIVEN: Mutex<((f64, f64), bool)> = Mutex::new((SMALLEST, false));
    /// One change at a time: a second click waits for the first to end.
    static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    const GLIDE: Duration = Duration::from_millis(320);

    pub(super) fn place<R: Runtime>(window: &WebviewWindow<R>, r: Rect) {
        // The size first: macOS changes it from the bottom edge.
        let _ = window.set_size(PhysicalSize::new(r.w as u32, r.h as u32));
        let _ = window.set_position(PhysicalPosition::new(r.x as i32, r.y as i32));
    }

    fn rect<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<Rect> {
        let (at, size) = (window.outer_position()?, window.inner_size()?);
        Ok(Rect {
            x: at.x.into(),
            y: at.y.into(),
            w: size.width.into(),
            h: size.height.into(),
        })
    }

    fn screen<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<Option<Rect>> {
        let monitor = window.current_monitor()?.or(window.primary_monitor()?);
        Ok(monitor.map(|m| {
            let area = m.work_area();
            Rect {
                x: area.position.x.into(),
                y: area.position.y.into(),
                w: area.size.width.into(),
                h: area.size.height.into(),
            }
        }))
    }

    pub async fn fit_to<R: Runtime>(
        window: WebviewWindow<R>,
        small: bool,
        animate: bool,
    ) -> tauri::Result<()> {
        let _one = CHANGING.lock().await;
        // Sizes are counted as the page lays itself out, enlarged text and all.
        let scale = window.scale_factor()? * text_size(&window);
        let maximized = window.is_maximized()?;
        // A maximized window is a full one already; becoming small undoes it.
        if maximized {
            if !small {
                return Ok(());
            }
            window.unmaximize()?;
        }
        let from = rect(&window)?;
        let Some(size) = next_size(from, scale, small, &mut LAST_FULL.lock()) else {
            return Ok(());
        };
        let Some(screen) = screen(&window)? else {
            return Ok(());
        };
        move_to(&window, from, fit(from, size, screen), animate).await;
        Ok(())
    }

    /// The size (physical) a window takes for the layout, or None when it
    /// stays. Leaving the full window remembers its size in `last_full`.
    pub(super) fn next_size(
        from: Rect,
        scale: f64,
        small: bool,
        last_full: &mut Option<(f64, f64)>,
    ) -> Option<(f64, f64)> {
        let (w, h) = target(from.w / scale, small, *last_full)?;
        if small {
            *last_full = Some((from.w / scale, from.h / scale));
        }
        Some((w * scale, h * scale))
    }

    pub(super) async fn move_to<R: Runtime>(
        window: &WebviewWindow<R>,
        from: Rect,
        to: Rect,
        animate: bool,
    ) {
        if animate {
            let started = Instant::now();
            while started.elapsed() < GLIDE {
                let t = started.elapsed().as_secs_f64() / GLIDE.as_secs_f64();
                place(window, glide(from, to, t));
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
        }
        place(window, to);
    }

    /// Where the small window of a first start goes: in the middle of the
    /// screen.
    pub(super) fn first_place(scale: f64, screen: Rect) -> Rect {
        fit(screen, (SMALL.0 * scale, SMALL.1 * scale), screen)
    }

    /// How many times as large as usual the window shows its content.
    fn text_size<R: Runtime>(window: &WebviewWindow<R>) -> f64 {
        let core = window.try_state::<std::sync::Arc<crate::core::Core>>();
        core.map_or(1.0, |c| f64::from(c.settings().text_size) / 100.0)
    }

    /// Shows everything at this text size (percent), coming from `before`: the
    /// web view enlarges all it draws, and the window keeps room for it. Both
    /// are the same at the start of the app.
    pub fn show_at<R: Runtime>(window: &WebviewWindow<R>, before: u32, percent: u32) {
        let zoom = f64::from(percent) / 100.0;
        let _ = window.set_zoom(zoom);
        let found = (|| {
            let scale = window.scale_factor().ok()?;
            let screen = screen(window).ok()??;
            Some((
                scale,
                screen,
                rect(window).ok()?,
                window.is_maximized().ok()?,
            ))
        })();
        let Some((scale, screen, now, maximized)) = found else {
            return;
        };
        let min = smallest(scale, zoom, screen);
        keep_smallest(window, min, maximized);
        let by = f64::from(percent) / f64::from(before);
        let next = resized(now, by, (min.0 * scale, min.1 * scale), screen);
        if !maximized && moves(before == percent, now, next, screen) {
            place(window, next);
        }
    }

    fn keep_smallest<R: Runtime>(window: &WebviewWindow<R>, want: (f64, f64), maximized: bool) {
        let away = maximized || window.is_minimized().unwrap_or(false);
        let set = {
            let (given, owed) = &mut *SMALLEST_GIVEN.lock();
            due(given, owed, away, want)
        };
        if let Some((w, h)) = set {
            let _ = window.set_min_size(Some(LogicalSize::new(w, h)));
        }
    }

    /// The smallest size depends on the screen, and a maximized window has not
    /// got it yet: looked at again after a change of scaling, and on the next
    /// change of size while it is owed.
    pub fn on_change<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
        let due = match event {
            WindowEvent::Resized(_) => SMALLEST_GIVEN.lock().1,
            other => matches!(other, WindowEvent::ScaleFactorChanged { .. }),
        };
        let Some(window) = window.get_webview_window(window.label()).filter(|_| due) else {
            return;
        };
        // After the event: the window is not to be changed from inside it.
        tauri::async_runtime::spawn(async move {
            if let (Ok(scale), Ok(Some(screen)), Ok(maximized)) = (
                window.scale_factor(),
                screen(&window),
                window.is_maximized(),
            ) {
                let want = smallest(scale, text_size(&window), screen);
                keep_smallest(&window, want, maximized);
            }
        });
    }

    /// The first start, before the window shows: in the middle, and never
    /// larger than the screen, or the title bar would be out of reach.
    pub fn start_small<R: Runtime>(window: &WebviewWindow<R>) {
        if let (Ok(scale), Ok(Some(screen))) = (window.scale_factor(), screen(window)) {
            place(window, first_place(scale, screen));
        }
    }
}

#[cfg(desktop)]
pub use desktop::{on_change, show_at, start_small};

/// Takes the size the chosen layout needs (nothing to do on Android).
#[tauri::command]
pub async fn fit_window<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    small: bool,
    animate: bool,
) -> Result<(), String> {
    #[cfg(desktop)]
    return desktop::fit_to(window, small, animate)
        .await
        .map_err(|e| e.to_string());
    #[cfg(mobile)]
    {
        let _ = (window, small, animate);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1040.0,
    };

    #[test]
    fn a_new_size_keeps_the_middle_and_stays_on_the_screen() {
        let now = Rect {
            x: 340.0,
            y: 120.0,
            w: 1240.0,
            h: 800.0,
        };
        let small = fit(now, SMALL, SCREEN);
        assert_eq!((small.x, small.y), (750.0, 160.0));
        // Growing from the corner is pushed back in, not past the edge.
        let corner = Rect {
            x: 1500.0,
            y: 320.0,
            ..small
        };
        let full = fit(corner, FULL, SCREEN);
        assert_eq!((full.x, full.y), (680.0, 240.0));
        // A screen smaller than the window: as large as it goes. A second
        // screen to the left has negative positions.
        let tiny = Rect {
            x: -800.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        assert_eq!(fit(corner, FULL, tiny), tiny);
        // The first start on a small, enlarged screen: the top is visible.
        let laptop = Rect {
            w: 1366.0,
            h: 708.0,
            ..SCREEN
        };
        let first = fit(laptop, (SMALL.0 * 1.25, SMALL.1 * 1.25), laptop);
        assert_eq!((first.y, first.h), (0.0, 708.0));
    }

    #[test]
    fn the_glide_starts_and_ends_exactly() {
        let to = fit(SCREEN, SMALL, SCREEN);
        assert_eq!(glide(SCREEN, to, 0.0), SCREEN);
        assert_eq!(glide(SCREEN, to, 1.0), to);
        assert_eq!(glide(SCREEN, to, 7.0), to);
        let half = glide(SCREEN, to, 0.5);
        assert!(half.w > to.w && half.w < SCREEN.w);
    }

    #[test]
    fn larger_text_takes_a_larger_window_within_the_screen() {
        // The same on every scaling: the system turns it into pixels.
        let sharp = Rect {
            w: 3840.0,
            h: 2080.0,
            ..SCREEN
        };
        assert_eq!(smallest(2.0, 1.0, sharp), SMALLEST);
        let min = smallest(1.0, 1.5, SCREEN);
        assert_eq!(min, (570.0, 560.0));
        // A small screen, enlarged: never more than it has room for.
        let laptop = Rect {
            w: 700.0,
            h: 512.0,
            ..SCREEN
        };
        assert_eq!(smallest(1.5, 2.0, laptop), (700.0 / 1.5, 512.0 / 1.5));

        let small = fit(SCREEN, SMALL, SCREEN);
        let larger = resized(small, 1.3, min, SCREEN);
        assert_eq!((larger.w, larger.h), (570.0, 936.0));
        let full = resized(fit(SCREEN, FULL, SCREEN), 2.0, min, SCREEN);
        assert_eq!((full.w, full.h), (1920.0, 1040.0));
        // Back to the usual size.
        let back = resized(larger, 1.0 / 1.3, smallest(1.0, 1.0, SCREEN), SCREEN);
        assert_eq!((back.w, back.h), (438.0, 720.0));
        // Unchanged, but taller than a small screen: brought within it.
        let kept = resized(small, 1.0, smallest(1.0, 1.0, laptop), laptop);
        assert_eq!((kept.y, kept.h), (0.0, 512.0));
        assert!(moves(true, small, kept, laptop));
        // One over two screens is wider than one of them: left at the start.
        let wide = Rect { w: 3000.0, ..small };
        let fitted = resized(wide, 1.0, min, SCREEN);
        assert!(!moves(true, wide, fitted, SCREEN));
        assert!(moves(false, wide, fitted, SCREEN));
        assert!(!moves(false, small, small, SCREEN));
    }

    #[test]
    fn a_maximized_window_gets_its_smallest_size_later() {
        let (mut given, mut owed) = (SMALLEST, false);
        let mut want = |away, size| (due(&mut given, &mut owed, away, size), owed);
        // Nothing new: the configured one.
        assert_eq!(want(false, SMALLEST), (None, false));
        let larger = (570.0, 560.0);
        assert_eq!(want(true, larger), (None, true));
        assert_eq!(want(false, larger), (Some(larger), false));
        assert_eq!(want(false, larger), (None, false));
        assert_eq!(want(false, SMALLEST), (Some(SMALLEST), false));
    }

    #[cfg(desktop)]
    #[test]
    fn a_window_without_a_screen_only_changes_its_zoom() {
        let app = crate::testing::app();
        let window = crate::testing::window(&app);
        desktop::show_at(&window, 100, 150);
    }

    #[test]
    fn only_a_window_of_the_other_kind_changes() {
        assert_eq!(target(1240.0, true, None), Some(SMALL));
        assert_eq!(target(420.0, true, None), None);
        assert_eq!(target(1100.0, false, None), None);
        assert_eq!(target(420.0, false, None), Some(FULL));
        assert_eq!(
            target(420.0, false, Some((1500.0, 900.0))),
            Some((1500.0, 900.0))
        );
    }

    #[cfg(desktop)]
    #[test]
    fn the_full_size_left_behind_is_the_one_taken_again() {
        let mut last = None;
        let full = Rect {
            x: 0.0,
            y: 0.0,
            w: 1500.0,
            h: 1050.0,
        };
        // Sizes are physical; the remembered one is not.
        assert_eq!(
            desktop::next_size(full, 1.5, true, &mut last),
            Some((630.0, 1080.0))
        );
        assert_eq!(last, Some((1000.0, 700.0)));
        let small = Rect {
            w: 630.0,
            h: 1080.0,
            ..full
        };
        assert_eq!(desktop::next_size(small, 1.5, true, &mut last), None);
        assert_eq!(
            desktop::next_size(small, 1.5, false, &mut last),
            Some((1500.0, 1050.0))
        );
    }

    #[cfg(desktop)]
    #[test]
    fn the_first_start_is_small_and_in_the_middle() {
        let first = desktop::first_place(1.25, SCREEN);
        assert_eq!((first.w, first.h), (525.0, 900.0));
        assert_eq!((first.x, first.y), (697.5, 70.0));
    }

    #[test]
    fn the_window_changes_size_over_the_command() {
        let rig = crate::testing::rig();
        for (small, animate) in [(true, false), (false, true)] {
            let args = serde_json::json!({ "small": small, "animate": animate });
            assert_eq!(rig.invoke("fit_window", args), Ok(serde_json::Value::Null));
        }
    }

    #[cfg(desktop)]
    #[test]
    fn only_an_animated_change_takes_the_time_of_the_glide() {
        let app = crate::testing::app();
        let window = crate::testing::window(&app);
        let to = fit(SCREEN, SMALL, SCREEN);
        let started = std::time::Instant::now();
        tauri::async_runtime::block_on(desktop::move_to(&window, SCREEN, to, true));
        assert!(started.elapsed() >= std::time::Duration::from_millis(320));
    }
}
