//! The application shell: actions, menus and the main window.

pub mod about;
mod selection;
mod window;

use std::sync::Arc;

use futures::FutureExt as _;
use gpui_kit::{
    App, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};

pub use selection::{ClickKind, Selection};
pub use window::ArgusWindow;

use crate::hosts::{Authentication, HostStore, KeychainPasswordStore, PasswordStore};
use crate::monitor::{Connect, MonitorStore};
use crate::ssh::{ScriptRunner, SshClient};

gpui_kit::actions!(argus, [About, Quit]);

/// Registers Argus's actions, key bindings and menus. Call once, after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &About, cx| {
        let Some(window) = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next())
        else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| about::show(window, cx));
    });
    // Key bindings come first: `set_menus` reads them to show each item's shortcut.
    let quit = if cfg!(target_os = "macos") {
        "cmd-q"
    } else {
        "ctrl-q"
    };
    cx.bind_keys([KeyBinding::new(quit, Quit, None)]);
    cx.set_menus(vec![Menu {
        name: "Argus".into(),
        items: vec![
            MenuItem::action("About Argus", About),
            MenuItem::separator(),
            MenuItem::action("Quit Argus", Quit),
        ],
        disabled: false,
    }]);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// Opens the main window over the user's hosts, with passwords in the system keychain.
pub fn open_main_window(cx: &mut App) -> anyhow::Result<()> {
    let passwords: Arc<dyn PasswordStore> = Arc::new(KeychainPasswordStore::new());
    let hosts = cx.new(|_| HostStore::open(HostStore::default_file(), passwords.clone()));
    let monitors = cx.new(|_| MonitorStore::new(ssh_connect(passwords)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(900.), px(600.)),
            cx,
        ))),
        window_min_size: Some(size(px(640.), px(400.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Argus".into()),
            ..Default::default()
        }),
        app_id: Some("argus".into()),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ArgusWindow::new(hosts, monitors, window, cx))
    })?;
    Ok(())
}

/// Connects with the system's OpenSSH client, reading the password, if the host has one, from
/// `passwords` off the UI thread.
fn ssh_connect(passwords: Arc<dyn PasswordStore>) -> Connect {
    std::rc::Rc::new(move |host, cx| {
        let passwords = passwords.clone();
        // Only hosts that use a password touch the keychain, which may prompt or be absent.
        let lookup = matches!(host.authentication, Authentication::Password).then(|| {
            let id = host.id;
            cx.background_spawn(async move { passwords.password(id) })
        });
        async move {
            let password = match lookup {
                Some(lookup) => lookup.await?,
                None => None,
            };
            let client: Arc<dyn ScriptRunner> = Arc::new(SshClient::new(host, password));
            Ok(client)
        }
        .boxed_local()
    })
}
