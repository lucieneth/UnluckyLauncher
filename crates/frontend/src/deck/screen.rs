//! How big the launcher is drawn in Gaming Mode.

use x11rb::connection::Connection;

const SCALE: &str = "GPUI_X11_SCALE_FACTOR";

/// GPUI takes the scale from the density of the screen, which makes everything more than twice as
/// big on the Steam Deck. Deck mode is already sized for that screen.
///
/// # Safety
/// Sets an environment variable, so no other thread may be running yet.
pub unsafe fn fit_gaming_mode() {
    // The user's own value counts
    if !*super::IN_GAMING_MODE || std::env::var_os(SCALE).is_some_and(|scale| !scale.is_empty()) {
        return;
    }
    let scale = match x11rb::connect(None) {
        Ok((connection, screen)) => connection.setup().roots.get(screen)
            .map_or(1., |screen| scale_for(screen.width_in_pixels, screen.height_in_pixels)),
        Err(err) => {
            eprintln!("Unable to read the size of the screen: {err}");
            1.
        },
    };
    unsafe { std::env::set_var(SCALE, scale.to_string()) };
}

/// A bigger screen, like a TV, shows the same layout larger. Twelfths are the steps of GPUI.
fn scale_for(width: u16, height: u16) -> f32 {
    let fit = (width as f32 / 1280.).min(height as f32 / 800.);
    ((fit * 12.).floor() / 12.).max(1.)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn the_layout_fits_every_screen() {
        for (width, height, scale) in
            [(1280, 800, 1.), (1280, 720, 1.), (1920, 1200, 1.5), (1920, 1080, 16. / 12.), (3840, 2160, 32. / 12.)]
        {
            assert_eq!(scale_for(width, height), scale, "{width}x{height}");
        }
    }
}
