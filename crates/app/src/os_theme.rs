//! The OS theme where the window layer cannot report it. On Windows the window reports
//! it itself, so this sends nothing. On Linux it reads the desktop portal's colour scheme on a
//! worker thread and sends each change.
//!
//! It also reads whether the OS asks for reduced motion, which no window layer reports: Windows'
//! Show animations and on Linux the portal's GNOME animations switch.
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{Context, Theme};

use crate::theme::set_reduce_motion;

/// Starts watching. The first reading, if it comes quickly, is applied before this returns, so
/// the first frame is already in the OS theme.
pub fn watch(ctx: Context) -> Receiver<Theme> {
    let (tx, rx) = channel();
    #[cfg(target_os = "linux")]
    {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // No portal (a bare window manager, say): the app keeps egui's fallback theme.
            let _ = portal::watch(
                |theme| {
                    if tx.send(theme).is_ok() {
                        ctx.request_repaint();
                    }
                },
                |reduce| {
                    set_reduce_motion(&ctx, reduce);
                    ctx.request_repaint();
                },
            );
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        drop(tx);
        // ponytail: read once at start; a change takes effect when the app next opens.
        set_reduce_motion(&ctx, reduce_motion());
    }
    if let Ok(theme) = rx.recv_timeout(std::time::Duration::from_millis(250)) {
        ctx.options_mut(|o| o.fallback_theme = theme);
    }
    rx
}

/// Windows' Settings > Accessibility > Visual effects > Animation effects, off.
#[cfg(windows)]
fn reduce_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: windows_sys::core::BOOL = 1;
    // SAFETY: this action writes one BOOL through the pointer, which points at `on`.
    let read =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    read != 0 && on == 0
}

#[cfg(target_os = "linux")]
mod portal {
    use std::pin::Pin;

    use eframe::egui::Theme;
    // zbus 6 has no blocking API and no stream combinators; its own futures-core re-export
    // polls the signal stream without a new dependency.
    use zbus::export::futures_core::Stream;
    use zbus::{Connection, OwnedVariant, Proxy, Variant};

    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    // ponytail: GNOME's switch only; KDE's animation speed would need its own key.
    const MOTION_NAMESPACE: &str = "org.gnome.desktop.interface";
    const MOTION_KEY: &str = "enable-animations";

    /// The portal's colour scheme: 1 prefers dark; 0 (no preference) and 2 show light.
    pub fn theme(scheme: &Variant) -> Option<Theme> {
        match scheme {
            Variant::U32(1) => Some(Theme::Dark),
            Variant::U32(_) => Some(Theme::Light),
            // Portals older than `ReadOne` wrap the value once more.
            Variant::Variant(inner) => theme(inner),
            _ => None,
        }
    }

    /// GNOME's animations switch: off asks for reduced motion.
    pub fn reduce_motion(animations: &Variant) -> Option<bool> {
        match animations {
            Variant::Bool(on) => Some(!on),
            Variant::Variant(inner) => reduce_motion(inner),
            _ => None,
        }
    }

    /// Sends the current theme and reduced motion, then each change until the session bus goes
    /// away. Blocks the calling thread, which runs the connection.
    pub fn watch(send: impl Fn(Theme), send_motion: impl Fn(bool)) -> zbus::Result<()> {
        zbus::block_on(watch_async(send, send_motion))
    }

    async fn read(settings: &Proxy<'_>, namespace: &str, key: &str) -> zbus::Result<OwnedVariant> {
        match settings.call("ReadOne", &(namespace, key)).await {
            Ok(value) => Ok(value),
            Err(_) => settings.call("Read", &(namespace, key)).await,
        }
    }

    async fn watch_async(send: impl Fn(Theme), send_motion: impl Fn(bool)) -> zbus::Result<()> {
        let bus = Connection::session().await?;
        let settings = Proxy::new(
            &bus,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )
        .await?;
        // Subscribe first, so a change while reading the current value is not missed.
        let mut changes = settings.receive_signal("SettingChanged").await?;
        // Desktops without GNOME's key leave the track sliding.
        if let Ok(animations) = read(&settings, MOTION_NAMESPACE, MOTION_KEY).await
            && let Some(reduce) = reduce_motion(&animations)
        {
            send_motion(reduce);
        }
        let scheme = read(&settings, NAMESPACE, KEY).await?;
        if let Some(theme) = theme(&scheme) {
            send(theme);
        }
        while let Some(change) =
            std::future::poll_fn(|cx| Pin::new(&mut changes).poll_next(cx)).await
        {
            let Ok((namespace, key, value)) = change
                .body()
                .deserialize::<(String, String, OwnedVariant)>()
            else {
                continue;
            };
            if namespace == NAMESPACE
                && key == KEY
                && let Some(theme) = theme(&value)
            {
                send(theme);
            }
            if namespace == MOTION_NAMESPACE
                && key == MOTION_KEY
                && let Some(reduce) = reduce_motion(&value)
            {
                send_motion(reduce);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_a_dark_preference_shows_dark() {
            assert_eq!(theme(&Variant::U32(0)), Some(Theme::Light));
            assert_eq!(theme(&Variant::U32(1)), Some(Theme::Dark));
            assert_eq!(theme(&Variant::U32(2)), Some(Theme::Light));
        }

        #[test]
        fn animations_switched_off_ask_for_reduced_motion() {
            assert_eq!(reduce_motion(&Variant::Bool(false)), Some(true));
            assert_eq!(reduce_motion(&Variant::Bool(true)), Some(false));
            let wrapped = Variant::Variant(Box::new(Variant::Bool(false)));
            assert_eq!(reduce_motion(&wrapped), Some(true));
            assert_eq!(reduce_motion(&Variant::U32(0)), None);
        }

        #[test]
        fn reads_the_older_portal_s_wrapped_value() {
            let wrapped = Variant::Variant(Box::new(Variant::U32(1)));
            assert_eq!(theme(&wrapped), Some(Theme::Dark));
        }
    }
}
