use gpui_kit::component::link::Link;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, img, rems,
};

use crate::assets;

/// The Wikipedia article on Argus's mythological namesake.
pub const NAMESAKE_URL: &str = "https://en.wikipedia.org/wiki/Argus_Panoptes";

/// Shows the About Argus dialog: the logo, the version and a link to the namesake.
pub fn show(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, window, _| {
        dialog
            .w(rems(22.).to_pixels(window.rem_size()))
            .child(AboutContent)
    });
}

#[derive(IntoElement)]
struct AboutContent;

impl RenderOnce for AboutContent {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let logo = if cx.theme().mode.is_dark() {
            assets::LOGO_DARK
        } else {
            assets::LOGO
        };
        v_flex()
            .items_center()
            .gap_3()
            .py_2()
            // The logo's artwork is 640 × 180.
            .child(img(logo).w_64().h(rems(4.5)))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                Link::new("namesake")
                    .href(NAMESAKE_URL)
                    .text_sm()
                    .child("Argus of the thousand eyes"),
            )
    }
}
