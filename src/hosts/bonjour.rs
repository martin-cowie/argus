use std::collections::HashMap;

use gpui_kit::{Context, Task};
use mdns_sd::{ServiceDaemon, ServiceEvent};

use super::suggestion::{HostSuggestion, natural_cmp};

/// Finds SSH servers advertised on the local network with DNS-SD (Bonjour).
///
/// Browsing starts when the browser is created and stops when it is dropped. It fails quietly,
/// leaving the hosts empty, if the network cannot be browsed.
pub struct BonjourBrowser {
    services: ServiceTable,
    daemon: Option<ServiceDaemon>,
    _task: Option<Task<()>>,
}

impl BonjourBrowser {
    const SERVICE_TYPE: &str = "_ssh._tcp.local.";

    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut browser = Self {
            services: ServiceTable::default(),
            daemon: None,
            _task: None,
        };
        let browse = ServiceDaemon::new().and_then(|daemon| {
            let events = daemon.browse(Self::SERVICE_TYPE)?;
            Ok((daemon, events))
        });
        match browse {
            Ok((daemon, events)) => {
                browser.daemon = Some(daemon);
                browser._task = Some(cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv_async().await {
                        let updated = this.update(cx, |browser, cx| {
                            if browser.services.apply(event) {
                                cx.notify();
                            }
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => log::error!("Cannot browse for {}: {error}", Self::SERVICE_TYPE),
        }
        browser
    }

    /// The servers found and resolved so far, sorted by hostname.
    pub fn hosts(&self) -> Vec<HostSuggestion> {
        self.services.hosts()
    }
}

impl Drop for BonjourBrowser {
    fn drop(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.shutdown();
        }
    }
}

/// The advertised service instances, by full name, resolved to a hostname and port.
#[derive(Default)]
struct ServiceTable(HashMap<String, HostSuggestion>);

impl ServiceTable {
    /// Applies a browsing event, returning whether the hosts changed.
    fn apply(&mut self, event: ServiceEvent) -> bool {
        match event {
            ServiceEvent::ServiceResolved(service) => {
                // DNS-SD reports fully qualified names, such as `nas.local.`.
                let hostname = service.host.strip_suffix('.').unwrap_or(&service.host);
                let host = HostSuggestion::new(hostname, service.port);
                self.0.insert(service.fullname.clone(), host.clone()) != Some(host)
            }
            ServiceEvent::ServiceRemoved(_, fullname) => self.0.remove(&fullname).is_some(),
            _ => false,
        }
    }

    fn hosts(&self) -> Vec<HostSuggestion> {
        let mut hosts: Vec<HostSuggestion> = self.0.values().cloned().collect();
        hosts.sort_by(|a, b| natural_cmp(&a.hostname, &b.hostname).then(a.port.cmp(&b.port)));
        hosts.dedup();
        hosts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdns_sd::ServiceInfo;
    use std::time::{Duration, Instant};

    #[test]
    fn finds_an_advertised_server() {
        if std::env::var_os("CI").is_some() {
            // CI runners may have no multicast DNS.
            return;
        }
        let advertiser = ServiceDaemon::new().unwrap();
        let instance = format!("Argus Test {}", &uuid::Uuid::new_v4().to_string()[..8]);
        let service = ServiceInfo::new(
            BonjourBrowser::SERVICE_TYPE,
            &instance,
            "argus-test.local.",
            "127.0.0.1",
            2299,
            None,
        )
        .unwrap();
        advertiser.register(service).unwrap();

        let browser = ServiceDaemon::new().unwrap();
        let events = browser.browse(BonjourBrowser::SERVICE_TYPE).unwrap();
        let mut table = ServiceTable::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !table.hosts().iter().any(|host| host.port == 2299) && Instant::now() < deadline {
            if let Ok(event) = events.recv_timeout(Duration::from_millis(100)) {
                table.apply(event);
            }
        }
        let _ = browser.shutdown();
        let _ = advertiser.shutdown();
        let host = table.hosts().into_iter().find(|host| host.port == 2299);
        assert_eq!(host, Some(HostSuggestion::new("argus-test.local", 2299)));
    }
}
