use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarGroup, SidebarMenu, SidebarMenuItem,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, img, rems,
};

use super::about;
use super::selection::{ClickKind, Selection};
use crate::assets::{self, ArgusIcon};
use crate::hosts::{AddHostForm, Authentication, HostId, HostStore, OnAdd, RemoteHost};
use crate::monitor::{MonitorPanel, MonitorStore};

/// The main window's root view: hosts in the sidebar, monitored hosts in the detail pane.
pub struct ArgusWindow {
    hosts: Entity<HostStore>,
    monitors: Entity<MonitorStore>,
    selection: Selection,
    _subscriptions: Vec<Subscription>,
}

impl ArgusWindow {
    pub fn new(
        hosts: Entity<HostStore>,
        monitors: Entity<MonitorStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Theme::sync_system_appearance(Some(window), cx);
        let subscriptions = vec![
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&monitors, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
            }),
        ];
        Self {
            hosts,
            monitors,
            selection: Selection::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    fn host_order(&self, cx: &App) -> Vec<HostId> {
        self.hosts
            .read(cx)
            .hosts()
            .iter()
            .map(|host| host.id)
            .collect()
    }

    /// Updates the selection for a click on a host; a double click also monitors.
    pub fn click_host(&mut self, id: HostId, event: &ClickEvent, cx: &mut Context<Self>) {
        let modifiers = event.modifiers();
        let kind = if modifiers.shift {
            ClickKind::Extend
        } else if modifiers.secondary(cx) {
            ClickKind::Toggle
        } else {
            ClickKind::Replace
        };
        // The second click of a double click acts on the selection the first one made.
        if event.click_count() < 2 {
            self.selection.click(id, kind, &self.host_order(cx));
        } else {
            self.monitor_from(id, cx);
        }
        cx.notify();
    }

    /// Starts monitoring the hosts a command on `id` acts on.
    pub fn monitor_from(&mut self, id: HostId, cx: &mut Context<Self>) {
        let targets = self.selection.targets(id, &self.host_order(cx));
        let hosts: Vec<RemoteHost> = self
            .hosts
            .read(cx)
            .hosts()
            .iter()
            .filter(|host| targets.contains(&host.id))
            .cloned()
            .collect();
        self.monitors
            .update(cx, |monitors, cx| monitors.monitor(hosts, cx));
    }

    /// Removes the hosts a command on `id` acts on, with their passwords, and stops monitoring
    /// them.
    pub fn remove_from(&mut self, id: HostId, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.selection.targets(id, &self.host_order(cx)) {
            self.monitors
                .update(cx, |monitors, cx| monitors.stop(id, cx));
            let removed = self.hosts.update(cx, |hosts, cx| {
                let removed = hosts.remove(id);
                cx.notify();
                removed
            });
            if let Err(error) = removed {
                let message = error.to_string();
                window.open_alert_dialog(cx, move |alert, _, _| {
                    alert
                        .title("Couldn’t Remove Host")
                        .description(message.clone())
                });
                return;
            }
            self.selection.remove(id);
        }
        cx.notify();
    }

    /// Opens the Add Host dialog.
    pub fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.hosts.clone();
        let view = cx.entity().downgrade();
        let on_add: OnAdd = Rc::new(move |host, password, _, cx| {
            hosts.update(cx, |hosts, cx| {
                hosts.add(host.clone(), password.as_deref())?;
                cx.notify();
                anyhow::Ok(())
            })?;
            let _ = view.update(cx, |this, cx| {
                this.selection.select_only(host.id);
                cx.notify();
            });
            Ok(())
        });
        let existing = self
            .hosts
            .read(cx)
            .hosts()
            .iter()
            .map(|h| h.hostname.clone())
            .collect();
        let form = cx.new(|cx| AddHostForm::new(existing, on_add, window, cx));
        window.open_dialog(cx, {
            let form = form.clone();
            move |dialog, window, _| {
                dialog
                    .title("Add Host")
                    .w(rems(34.).to_pixels(window.rem_size()))
                    .child(form.clone())
            }
        });
        form.update(cx, |form, cx| form.focus(window, cx));
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let items = self.hosts.read(cx).hosts().iter().map(|host| {
            let id = host.id;
            let (click, monitor, remove) = (view.clone(), view.clone(), view.clone());
            let auth_icon = match host.authentication {
                Authentication::Key { .. } => ArgusIcon::KeyRound,
                Authentication::Password => ArgusIcon::Lock,
            };
            let auth_description = host.authentication_description();
            SidebarMenuItem::new(host.display_name())
                .icon(IconName::Eye)
                .active(self.selection.is_selected(id))
                .on_click(move |event, _, cx| {
                    let _ = click.update(cx, |this, cx| this.click_host(id, event, cx));
                })
                .suffix(move |_, cx| {
                    div()
                        .id(gpui_kit::ElementId::Name(format!("auth-{id}").into()))
                        .tooltip({
                            let description = auth_description.clone();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(description.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(
                            Icon::new(auth_icon)
                                .xsmall()
                                .text_color(cx.theme().muted_foreground),
                        )
                })
                .context_menu(move |menu, _, _| {
                    let (monitor, remove) = (monitor.clone(), remove.clone());
                    menu.item(PopupMenuItem::new("Monitor").on_click(move |_, _, cx| {
                        let _ = monitor.update(cx, |this, cx| this.monitor_from(id, cx));
                    }))
                    .separator()
                    .item(
                        PopupMenuItem::new("Remove")
                            .danger()
                            .on_click(move |_, window, cx| {
                                let _ =
                                    remove.update(cx, |this, cx| this.remove_from(id, window, cx));
                            }),
                    )
                })
        });

        Sidebar::new("hosts")
            .collapsible(SidebarCollapsible::None)
            .w_64()
            .child(SidebarGroup::new("Hosts").child(SidebarMenu::new().children(items)))
            .footer(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        Button::new("add-host")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("Add Host")
                            .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx))),
                    )
                    // macOS puts About in the application menu; elsewhere there is no menu bar.
                    .when(!cfg!(target_os = "macos"), |this| {
                        this.child(
                            Button::new("about")
                                .ghost()
                                .small()
                                .icon(IconName::Info)
                                .tooltip("About Argus")
                                .on_click(|_, window, cx| about::show(window, cx)),
                        )
                    }),
            )
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let monitors = self.monitors.read(cx).monitors().to_vec();
        if !monitors.is_empty() {
            let store = self.monitors.clone();
            return v_flex()
                .id("monitors")
                .size_full()
                .p_4()
                .gap_3()
                .children(monitors.into_iter().map(|monitor| {
                    let id = monitor.read(cx).host().id;
                    let store = store.clone();
                    MonitorPanel::new(monitor, move |_, _, cx| {
                        store.update(cx, |store, cx| store.stop(id, cx));
                    })
                }))
                .overflow_y_scrollbar()
                .into_any_element();
        }

        let empty = if self.hosts.read(cx).hosts().is_empty() {
            let logo = if cx.theme().mode.is_dark() {
                assets::LOGO_DARK
            } else {
                assets::LOGO
            };
            Empty::new()
                .header(
                    EmptyHeader::new()
                        // The logo's artwork is 640 × 180.
                        .media(EmptyMedia::new().child(img(logo).w_80().h(rems(5.625))))
                        .description(
                            EmptyDescription::new().child("Add a host to start watching it."),
                        ),
                )
                .content(
                    EmptyContent::new().child(
                        Button::new("add-first-host")
                            .outline()
                            .label("Add Host…")
                            .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx))),
                    ),
                )
        } else {
            Empty::new().header(
                EmptyHeader::new()
                    .media(
                        EmptyMedia::new()
                            .with_variant(EmptyMediaVariant::Icon)
                            .child(Icon::new(IconName::Eye)),
                    )
                    .title(EmptyTitle::new().child("Argus"))
                    .description(
                        EmptyDescription::new()
                            .child("Select hosts and choose Monitor from their context menu."),
                    ),
            )
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(empty)
            .into_any_element()
    }
}

impl Render for ArgusWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .items_stretch()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_detail(cx)),
            )
    }
}
