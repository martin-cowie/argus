//! The app's own images and icons, served alongside GPUI Kit's default icons.

use std::borrow::Cow;

use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};

/// Argus's assets, falling back to GPUI Kit's for everything else.
pub struct Assets;

/// The wordmark, for light backgrounds.
pub const LOGO: &str = "argus/logo.svg";
/// The wordmark, for dark backgrounds.
pub const LOGO_DARK: &str = "argus/logo-dark.svg";

const FILES: &[(&str, &[u8])] = &[
    (LOGO, include_bytes!("../assets/Logo.svg")),
    (LOGO_DARK, include_bytes!("../assets/Logo-dark.svg")),
    (
        "argus/icons/key-round.svg",
        include_bytes!("../assets/icons/key-round.svg"),
    ),
    (
        "argus/icons/lock.svg",
        include_bytes!("../assets/icons/lock.svg"),
    ),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match FILES.iter().find(|(name, _)| *name == path) {
            Some((_, data)) => Ok(Some(Cow::Borrowed(data))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_kit::assets::Assets.list(path)?;
        names.extend(
            FILES
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

/// Icons that GPUI Kit's default set leaves out, from Lucide.
#[derive(Clone, Copy)]
pub enum ArgusIcon {
    KeyRound,
    Lock,
}

impl IconNamed for ArgusIcon {
    fn path(self) -> SharedString {
        match self {
            ArgusIcon::KeyRound => "argus/icons/key-round.svg",
            ArgusIcon::Lock => "argus/icons/lock.svg",
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_own_files_and_kit_icons() {
        assert!(Assets.load(LOGO).unwrap().is_some());
        assert!(Assets.load(&ArgusIcon::Lock.path()).unwrap().is_some());
        assert!(Assets.load("icons/eye.svg").unwrap().is_some());
        assert!(Assets.list("argus/").unwrap().len() >= FILES.len());
    }
}
