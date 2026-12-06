use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Axis, Context, Entity, IntoElement, ParentElement as _,
    PathPromptOptions, Render, Styled as _, Subscription, Task, WeakEntity, Window, div,
};
use uuid::Uuid;

use super::{BonjourBrowser, HostDraft, HostSuggestion, Method, RemoteHost, known_hosts, merge};
use crate::ssh::{ScriptRunner as _, SshClient};

/// Saves a new host with its password, if any. An error is shown to the user and keeps the
/// form open.
pub type OnAdd =
    Rc<dyn Fn(RemoteHost, Option<String>, &mut Window, &mut App) -> anyhow::Result<()>>;

/// The state of a connection test started from the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionTest {
    Running,
    Succeeded,
    Failed(String),
}

/// The form for adding a Unix host reached over SSH, shown in a dialog.
///
/// The form owns its fields and connection test; adding the host is left to its owner.
pub struct AddHostForm {
    hostname: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    key_path: Entity<InputState>,
    password: Entity<InputState>,
    method: Method,
    connection_test: Option<ConnectionTest>,
    test_task: Option<Task<()>>,
    bonjour: Entity<BonjourBrowser>,
    known_hosts: Vec<HostSuggestion>,
    /// The hostnames already added, which are left out of the suggestions.
    existing_hostnames: Vec<String>,
    on_add: OnAdd,
    _subscriptions: Vec<Subscription>,
}

impl AddHostForm {
    pub fn new(
        existing_hostnames: Vec<String>,
        on_add: OnAdd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = HostDraft::default();
        let input =
            |placeholder: &str, value: &str, window: &mut Window, cx: &mut Context<Self>| {
                let (placeholder, value) = (placeholder.to_owned(), value.to_owned());
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                })
            };
        let hostname = input("server.example.com", &draft.hostname, window, cx);
        let port = input("22", &draft.port, window, cx);
        let username = input("Username", &draft.username, window, cx);
        let key_path = input("~/.ssh/id_ed25519", &draft.key_path, window, cx);
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));

        let subscriptions =
            [&hostname, &port, &username, &key_path, &password]
                .into_iter()
                .map(|field| {
                    cx.subscribe_in(field, window, |this, _, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::Change => this.draft_changed(cx),
                            InputEvent::PressEnter { .. } => this.add(window, cx),
                            InputEvent::Focus | InputEvent::Blur => {}
                        }
                    })
                })
                .collect();

        let bonjour = cx.new(BonjourBrowser::new);
        let mut subscriptions: Vec<Subscription> = subscriptions;
        subscriptions.push(cx.observe(&bonjour, |_, _, cx| cx.notify()));

        // known_hosts is read off the UI thread.
        cx.spawn(async move |this, cx| {
            let hosts = cx
                .background_spawn(async {
                    known_hosts::default_file()
                        .map(|file| known_hosts::load(&file))
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.known_hosts = hosts;
                cx.notify();
            });
        })
        .detach();

        Self {
            hostname,
            port,
            username,
            key_path,
            password,
            method: draft.method,
            connection_test: None,
            test_task: None,
            bonjour,
            known_hosts: Vec::new(),
            existing_hostnames,
            on_add,
            _subscriptions: subscriptions,
        }
    }

    /// Moves keyboard focus to the hostname field.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.hostname
            .update(cx, |state, cx| state.focus(window, cx));
    }

    /// The form's contents.
    pub fn draft(&self, cx: &App) -> HostDraft {
        HostDraft {
            hostname: self.hostname.read(cx).value().to_string(),
            port: self.port.read(cx).value().to_string(),
            username: self.username.read(cx).value().to_string(),
            method: self.method,
            key_path: self.key_path.read(cx).value().to_string(),
            password: self.password.read(cx).value().to_string(),
        }
    }

    pub fn connection_test(&self) -> Option<&ConnectionTest> {
        self.connection_test.as_ref()
    }

    /// The Bonjour and `known_hosts` suggestions for the hostname typed so far, in that order.
    pub fn suggestions(&self, cx: &App) -> Vec<Vec<HostSuggestion>> {
        merge(
            &[self.bonjour.read(cx).hosts(), self.known_hosts.clone()],
            self.existing_hostnames.iter().map(String::as_str),
            &self.hostname.read(cx).value(),
        )
    }

    pub fn set_method(&mut self, method: Method, cx: &mut Context<Self>) {
        self.method = method;
        self.draft_changed(cx);
    }

    /// Fills in the hostname and port from a suggestion.
    pub fn choose(
        &mut self,
        suggestion: &HostSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hostname.update(cx, |state, cx| {
            state.set_value(suggestion.hostname.clone(), window, cx)
        });
        self.port.update(cx, |state, cx| {
            state.set_value(suggestion.port.to_string(), window, cx)
        });
        self.draft_changed(cx);
    }

    /// Any change to the form cancels a connection test, whose outcome no longer describes it.
    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        self.test_task = None;
        self.connection_test = None;
        cx.notify();
    }

    /// Connects to the host described by the form and runs a no-op command, saving nothing.
    pub fn test(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        let Some(host) = draft.make_host(Uuid::new_v4()) else {
            return;
        };
        let client = SshClient::new(host, draft.password_to_store().map(str::to_owned));
        self.connection_test = Some(ConnectionTest::Running);
        self.test_task = Some(cx.spawn(async move |this, cx| {
            let outcome = match client.run("true").await {
                Ok(_) => ConnectionTest::Succeeded,
                Err(error) => ConnectionTest::Failed(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.connection_test = Some(outcome);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Hands the host to the owner and closes the dialog, or explains why it could not be added.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        let Some(host) = draft.make_host(Uuid::new_v4()) else {
            return;
        };
        let password = draft.password_to_store().map(str::to_owned);
        match (self.on_add)(host, password, window, cx) {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                let message = error.to_string();
                window.open_alert_dialog(cx, move |alert, _, _| {
                    alert
                        .title("Couldn’t Add Host")
                        .description(message.clone())
                });
            }
        }
    }

    fn choose_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.key_path.update(cx, |state, cx| {
                    state.set_value(path.display().to_string(), window, cx)
                });
                this.draft_changed(cx);
            });
        })
        .detach();
    }

    fn render_hostname_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_suggestions = self.suggestions(cx).iter().any(|source| !source.is_empty());
        let form = cx.entity().downgrade();
        h_flex()
            .gap_1()
            .child(div().flex_1().min_w_0().child(Input::new(&self.hostname)))
            .child(
                Button::new("choose-host")
                    .ghost()
                    .small()
                    .icon(IconName::ChevronDown)
                    .tooltip("Choose a Host")
                    .disabled(!has_suggestions)
                    .dropdown_menu(move |menu, _, cx| suggestions_menu(menu, &form, cx)),
            )
    }

    fn render_credential_field(&self, cx: &mut Context<Self>) -> Field {
        match self.method {
            Method::Key => Field::new().label("Key file").child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.key_path)))
                    .child(
                        Button::new("choose-key")
                            .outline()
                            .label("Choose…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_key(window, cx)),
                            ),
                    ),
            ),
            Method::Password => Field::new()
                .label("Password")
                .child(Input::new(&self.password).mask_toggle()),
        }
    }

    fn render_test_status(&self, cx: &App) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let (icon, color, label) = match self.connection_test.as_ref()? {
            ConnectionTest::Running => return Some(Spinner::new().small().into_any_element()),
            ConnectionTest::Succeeded => (IconName::CircleCheck, theme.success, "Connected"),
            ConnectionTest::Failed(_) => (IconName::CircleX, theme.danger, "Failed"),
        };
        Some(
            h_flex()
                .gap_1()
                .text_color(color)
                .child(Icon::new(icon).small())
                .child(label)
                .into_any_element(),
        )
    }
}

fn suggestions_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    form: &WeakEntity<AddHostForm>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let Some(entity) = form.upgrade() else {
        return menu;
    };
    let suggestions = entity.read(cx).suggestions(cx);
    let mut menu = menu;
    for (title, hosts) in ["Local Network", "Known Hosts"]
        .into_iter()
        .zip(suggestions)
    {
        if hosts.is_empty() {
            continue;
        }
        menu = menu.label(title);
        for host in hosts {
            let form = form.clone();
            menu = menu.item(
                PopupMenuItem::new(host.label()).on_click(move |_, window, cx| {
                    let _ = form.update(cx, |this, cx| this.choose(&host, window, cx));
                }),
            );
        }
    }
    menu
}

impl Render for AddHostForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft(cx);
        let message = draft
            .problem()
            .map(str::to_owned)
            .or_else(|| match &self.connection_test {
                Some(ConnectionTest::Failed(message)) => Some(message.clone()),
                _ => None,
            });
        let is_testing = self.connection_test == Some(ConnectionTest::Running);

        v_flex()
            .gap_4()
            .child(
                Form::new()
                    .label_layout(Axis::Horizontal)
                    .child(
                        Field::new()
                            .label("Hostname or IP address")
                            .child(self.render_hostname_field(cx)),
                    )
                    .child(Field::new().label("Port").child(Input::new(&self.port)))
                    .child(
                        Field::new()
                            .label("Username")
                            .child(Input::new(&self.username)),
                    )
                    .child(
                        Field::new().label("Authenticate with").child(
                            RadioGroup::horizontal("method")
                                .children(Method::ALL.map(Method::label))
                                .selected_index(Method::ALL.iter().position(|m| *m == self.method))
                                .on_change(cx.listener(|this, index: &usize, _, cx| {
                                    this.set_method(Method::ALL[*index], cx)
                                })),
                        ),
                    )
                    .child(self.render_credential_field(cx)),
            )
            .when_some(message, |this, message| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(message),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("test")
                            .outline()
                            .label("Test")
                            .disabled(!draft.is_valid() || is_testing)
                            .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                    )
                    .children(self.render_test_status(cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add")
                            .primary()
                            .label("Add")
                            .disabled(!draft.is_valid())
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
    }
}
