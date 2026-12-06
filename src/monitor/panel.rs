use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, Window, div,
};

use super::{HostMonitor, LoadChart, MonitorStatus};

/// A monitored host's operating system and load, with a button to stop monitoring it.
type OnClose = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct MonitorPanel {
    monitor: Entity<HostMonitor>,
    on_close: OnClose,
}

impl MonitorPanel {
    pub fn new(
        monitor: Entity<HostMonitor>,
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            monitor,
            on_close: Rc::new(on_close),
        }
    }
}

impl RenderOnce for MonitorPanel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let monitor = self.monitor.read(cx);
        let id = monitor.host().id.to_string();
        let element_id = |part: &str| ElementId::Name(SharedString::from(format!("{part}-{id}")));
        let on_close = self.on_close.clone();
        let theme = cx.theme();

        let title = h_flex()
            .w_full()
            .gap_2()
            .child(Icon::new(IconName::Eye).text_color(theme.muted_foreground))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_semibold()
                    .truncate()
                    .child(monitor.host().display_name()),
            )
            .child(
                Button::new(element_id("stop"))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Stop Monitoring")
                    .on_click(move |event, window, cx| on_close(event, window, cx)),
            );

        let status = match monitor.status() {
            MonitorStatus::Connecting => Some(progress("Connecting…")),
            MonitorStatus::Monitoring if monitor.samples().is_empty() => {
                Some(progress("Waiting for load…"))
            }
            MonitorStatus::Monitoring => None,
            MonitorStatus::Failed(message) => Some(
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::TriangleAlert).text_color(theme.warning))
                    .child(div().flex_1().min_w_0().child(message.clone()))
                    .into_any_element(),
            ),
        };

        GroupBox::new()
            .id(element_id("monitor"))
            .outline()
            .w_full()
            .title(title)
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .when_some(monitor.system(), |this, system| {
                        let os = &system.operating_system;
                        this.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} {}", os.name, os.version)),
                        )
                    })
                    .when(!monitor.samples().is_empty(), |this| {
                        this.child(LoadChart::new(
                            element_id("load"),
                            monitor.samples().iter().copied(),
                            monitor.system().and_then(|system| system.processor_count),
                        ))
                    })
                    .children(status),
            )
    }
}

fn progress(label: &'static str) -> gpui_kit::AnyElement {
    h_flex()
        .gap_2()
        .child(Spinner::new().small())
        .child(label)
        .into_any_element()
}
