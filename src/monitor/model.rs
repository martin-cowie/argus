use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::StreamExt as _;
use futures::future::LocalBoxFuture;
use gpui_kit::{AppContext as _, AsyncApp, Context, Entity, Subscription, Task, WeakEntity};

use super::{LoadAverage, SystemInfo};
use crate::hosts::{HostId, RemoteHost};
use crate::ssh::{ScriptRunner, SshError};

/// Opens a connection for running scripts on a host.
pub type Connect = Rc<
    dyn Fn(
        RemoteHost,
        &mut AsyncApp,
    ) -> LocalBoxFuture<'static, anyhow::Result<Arc<dyn ScriptRunner>>>,
>;

/// The hosts being monitored, in the order monitoring started.
///
/// The store notifies its observers when a monitor is added or removed, and whenever one of its
/// monitors changes.
pub struct MonitorStore {
    monitors: Vec<Entity<HostMonitor>>,
    connect: Connect,
    _observations: Vec<(HostId, Subscription)>,
}

impl MonitorStore {
    /// Creates an empty store whose monitors connect to their hosts with `connect`.
    pub fn new(connect: Connect) -> Self {
        Self {
            monitors: Vec::new(),
            connect,
            _observations: Vec::new(),
        }
    }

    pub fn monitors(&self) -> &[Entity<HostMonitor>] {
        &self.monitors
    }

    /// Starts monitoring hosts, skipping any already monitored.
    pub fn monitor(&mut self, hosts: impl IntoIterator<Item = RemoteHost>, cx: &mut Context<Self>) {
        for host in hosts {
            if self
                .monitors
                .iter()
                .any(|monitor| monitor.read(cx).host.id == host.id)
            {
                continue;
            }
            let id = host.id;
            let connect = self.connect.clone();
            let monitor = cx.new(|cx| HostMonitor::new(host, connect, cx));
            self._observations
                .push((id, cx.observe(&monitor, |_, _, cx| cx.notify())));
            self.monitors.push(monitor);
        }
        cx.notify();
    }

    /// Stops monitoring a host and disconnects from it. Nothing happens if it is not monitored.
    pub fn stop(&mut self, host: HostId, cx: &mut Context<Self>) {
        let Some(index) = self
            .monitors
            .iter()
            .position(|m| m.read(cx).host.id == host)
        else {
            return;
        };
        let monitor = self.monitors.remove(index);
        monitor.update(cx, |monitor, _| monitor.cancel());
        self._observations.retain(|(id, _)| *id != host);
        cx.notify();
    }
}

/// How far monitoring a host has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MonitorStatus {
    Connecting,
    Monitoring,
    Failed(String),
}

/// A load average and when it was received.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadSample {
    pub at: SystemTime,
    pub load: LoadAverage,
}

/// Monitors one host in the background: identifies its system, then samples its load.
///
/// Dropping the monitor, or calling [`HostMonitor::cancel`], disconnects.
pub struct HostMonitor {
    host: RemoteHost,
    status: MonitorStatus,
    system: Option<SystemInfo>,
    samples: VecDeque<LoadSample>,
    task: Option<Task<()>>,
}

impl HostMonitor {
    /// How much load history is kept.
    pub const HISTORY: Duration = Duration::from_secs(10 * 60);

    /// Starts connecting to `host`.
    pub fn new(host: RemoteHost, connect: Connect, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn({
            let host = host.clone();
            async move |this, cx| {
                let outcome = Self::run(&this, host, connect, cx).await;
                if let Err(error) = outcome {
                    let _ = this.update(cx, |monitor, cx| {
                        monitor.status = MonitorStatus::Failed(error.to_string());
                        cx.notify();
                    });
                }
            }
        });
        Self {
            host,
            status: MonitorStatus::Connecting,
            system: None,
            samples: VecDeque::new(),
            task: Some(task),
        }
    }

    pub fn host(&self) -> &RemoteHost {
        &self.host
    }

    pub fn status(&self) -> &MonitorStatus {
        &self.status
    }

    pub fn system(&self) -> Option<&SystemInfo> {
        self.system.as_ref()
    }

    /// The load samples received within [`Self::HISTORY`], oldest first.
    pub fn samples(&self) -> &VecDeque<LoadSample> {
        &self.samples
    }

    /// Disconnects from the host, keeping what has been received.
    pub fn cancel(&mut self) {
        self.task = None;
    }

    async fn run(
        this: &WeakEntity<Self>,
        host: RemoteHost,
        connect: Connect,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        let runner = connect(host, cx).await?;
        let system = SystemInfo::fetch(&*runner).await?;
        this.update(cx, |monitor, cx| {
            monitor.system = Some(system);
            monitor.status = MonitorStatus::Monitoring;
            cx.notify();
        })?;
        let mut lines = runner.lines(LoadAverage::SCRIPT);
        while let Some(line) = lines.next().await {
            let load = LoadAverage::parse(&line?).ok_or(SshError::UnexpectedOutput)?;
            this.update(cx, |monitor, cx| {
                monitor.record(load, SystemTime::now(), cx)
            })?;
        }
        anyhow::bail!("The connection closed.")
    }

    fn record(&mut self, load: LoadAverage, at: SystemTime, cx: &mut Context<Self>) {
        let cutoff = at
            .checked_sub(Self::HISTORY)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        while self
            .samples
            .front()
            .is_some_and(|sample| sample.at < cutoff)
        {
            self.samples.pop_front();
        }
        self.samples.push_back(LoadSample { at, load });
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hosts::Authentication;
    use crate::monitor::OperatingSystem;
    use futures::FutureExt as _;
    use futures::future::BoxFuture;
    use futures::stream::BoxStream;
    use gpui_kit::TestAppContext;
    use uuid::Uuid;

    /// A host that answers scripts with canned output.
    #[derive(Clone)]
    pub struct FakeHost {
        /// What `run` prints, as `SystemInfo::SCRIPT` would.
        pub output: String,
        /// The lines `lines` prints.
        pub lines: Vec<String>,
        /// Whether the `lines` stream stays open after the last line, as a live connection would.
        pub stays_connected: bool,
    }

    impl FakeHost {
        pub fn new(lines: &[&str], stays_connected: bool) -> Self {
            Self {
                output: "Debian GNU/Linux\n12 (bookworm)\n4\n".into(),
                lines: lines.iter().map(|line| line.to_string()).collect(),
                stays_connected,
            }
        }

        pub fn connect(self) -> Connect {
            Rc::new(move |_, _| {
                let host: Arc<dyn ScriptRunner> = Arc::new(self.clone());
                async move { Ok(host) }.boxed_local()
            })
        }
    }

    impl ScriptRunner for FakeHost {
        fn run(&self, _: &str) -> BoxFuture<'static, anyhow::Result<String>> {
            futures::future::ready(Ok(self.output.clone())).boxed()
        }

        fn lines(&self, _: &str) -> BoxStream<'static, anyhow::Result<String>> {
            let lines = futures::stream::iter(self.lines.clone().into_iter().map(Ok));
            if self.stays_connected {
                lines.chain(futures::stream::pending()).boxed()
            } else {
                lines.boxed()
            }
        }
    }

    pub fn host(name: &str) -> RemoteHost {
        RemoteHost {
            id: Uuid::new_v4(),
            hostname: name.into(),
            port: 22,
            username: "pi".into(),
            authentication: Authentication::Password,
        }
    }

    fn store(connect: Connect, cx: &mut TestAppContext) -> Entity<MonitorStore> {
        cx.new(|_| MonitorStore::new(connect))
    }

    #[gpui_kit::test]
    fn reports_operating_system_and_load(cx: &mut TestAppContext) {
        let store = store(
            FakeHost::new(&["0.50 0.40 0.30", "1.00 0.50 0.25"], false).connect(),
            cx,
        );
        store.update(cx, |store, cx| store.monitor([host("nas")], cx));
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            let monitor = store.monitors()[0].read(cx);
            assert_eq!(
                monitor.system(),
                Some(&SystemInfo {
                    operating_system: OperatingSystem {
                        name: "Debian GNU/Linux".into(),
                        version: "12 (bookworm)".into(),
                    },
                    processor_count: Some(4),
                })
            );
            let loads: Vec<_> = monitor.samples().iter().map(|sample| sample.load).collect();
            assert_eq!(
                loads,
                [
                    LoadAverage::new(0.5, 0.4, 0.3),
                    LoadAverage::new(1.0, 0.5, 0.25)
                ]
            );
            assert_eq!(
                monitor.status(),
                &MonitorStatus::Failed("The connection closed.".into())
            );
        });
    }

    #[gpui_kit::test]
    fn reports_connection_failure(cx: &mut TestAppContext) {
        let connect: Connect = Rc::new(|_, _| {
            async { Err(SshError::ConnectionFailed("Connection refused".into()).into()) }
                .boxed_local()
        });
        let store = store(connect, cx);
        store.update(cx, |store, cx| store.monitor([host("nas")], cx));
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            assert_eq!(
                store.monitors()[0].read(cx).status(),
                &MonitorStatus::Failed("Connection refused".into())
            );
        });
    }

    #[gpui_kit::test]
    fn reports_unexpected_load_output(cx: &mut TestAppContext) {
        let store = store(FakeHost::new(&["sysctl: unknown oid"], false).connect(), cx);
        store.update(cx, |store, cx| store.monitor([host("nas")], cx));
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            assert_eq!(
                store.monitors()[0].read(cx).status(),
                &MonitorStatus::Failed(SshError::UnexpectedOutput.to_string())
            );
        });
    }

    #[gpui_kit::test]
    fn monitors_each_host_once_in_order(cx: &mut TestAppContext) {
        let store = store(FakeHost::new(&[], true).connect(), cx);
        let (nas, router) = (host("nas"), host("router"));
        store.update(cx, |store, cx| {
            store.monitor([nas.clone()], cx);
            store.monitor([router.clone(), nas.clone()], cx);
            let ids: Vec<_> = store
                .monitors()
                .iter()
                .map(|m| m.read(cx).host().id)
                .collect();
            assert_eq!(ids, [nas.id, router.id]);
        });
    }

    #[gpui_kit::test]
    fn stop_removes_monitor_and_disconnects(cx: &mut TestAppContext) {
        let store = store(FakeHost::new(&["0.50 0.40 0.30"], true).connect(), cx);
        let nas = host("nas");
        store.update(cx, |store, cx| store.monitor([nas.clone()], cx));
        cx.run_until_parked();
        let monitor = store.read_with(cx, |store, _| store.monitors()[0].clone());
        monitor.read_with(cx, |monitor, _| assert_eq!(monitor.samples().len(), 1));
        store.update(cx, |store, cx| store.stop(nas.id, cx));
        cx.run_until_parked();
        store.read_with(cx, |store, _| assert!(store.monitors().is_empty()));
        monitor.read_with(cx, |monitor, _| {
            assert!(monitor.task.is_none());
            assert_eq!(monitor.status(), &MonitorStatus::Monitoring);
        });
    }

    #[gpui_kit::test]
    fn forgets_samples_older_than_the_history(cx: &mut TestAppContext) {
        let monitor =
            cx.new(|cx| HostMonitor::new(host("nas"), FakeHost::new(&[], true).connect(), cx));
        let start = SystemTime::now();
        monitor.update(cx, |monitor, cx| {
            let load = LoadAverage::new(1.0, 1.0, 1.0);
            monitor.record(load, start, cx);
            monitor.record(load, start + HostMonitor::HISTORY, cx);
            assert_eq!(monitor.samples().len(), 2);
            monitor.record(
                load,
                start + HostMonitor::HISTORY + Duration::from_secs(1),
                cx,
            );
            assert_eq!(monitor.samples().len(), 2);
            assert_eq!(monitor.samples()[0].at, start + HostMonitor::HISTORY);
        });
    }
}
