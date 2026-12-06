use std::time::Duration;

/// A host's load averages over the last one, five and fifteen minutes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadAverage {
    pub one_minute: f64,
    pub five_minutes: f64,
    pub fifteen_minutes: f64,
}

impl LoadAverage {
    /// How often [`Self::SCRIPT`] prints a sample.
    pub const INTERVAL: Duration = Duration::from_secs(5);

    /// A POSIX shell script that prints the three load averages on a line, every
    /// [`Self::INTERVAL`].
    ///
    /// Linux exposes them in `/proc/loadavg`; macOS and the BSDs through `sysctl`.
    pub const SCRIPT: &str = "\
# ssh forwards the local locale, which could otherwise print decimal commas.
LC_ALL=C
export LC_ALL
while :; do
    if [ -r /proc/loadavg ]; then
        cut -d ' ' -f 1-3 /proc/loadavg
    else
        sysctl -n vm.loadavg | tr -d '{}'
    fi || exit
    sleep 5
done
";

    pub fn new(one_minute: f64, five_minutes: f64, fifteen_minutes: f64) -> Self {
        Self {
            one_minute,
            five_minutes,
            fifteen_minutes,
        }
    }

    /// Parses a line printed by [`Self::SCRIPT`]: three decimal numbers separated by
    /// whitespace.
    pub fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [one, five, fifteen] = fields.as_slice() else {
            return None;
        };
        let parse = |field: &str| field.parse::<f64>().ok().filter(|value| value.is_finite());
        Some(Self::new(parse(one)?, parse(five)?, parse(fifteen)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_three_averages() {
        for line in ["0.52 0.58 0.59", " 1.95 2.10 2.27 "] {
            let load = LoadAverage::parse(line).unwrap();
            assert!(load.one_minute > 0.5 && load.five_minutes > 0.5 && load.fifteen_minutes > 0.5);
        }
    }

    #[test]
    fn rejects_other_lines() {
        for line in [
            "",
            "0.52 0.58",
            "0.52 0.58 0.59 1/123",
            "0,52 0,58 0,59",
            "inf 1 1",
        ] {
            assert_eq!(LoadAverage::parse(line), None, "{line}");
        }
    }

    #[test]
    fn interval_matches_the_script() {
        assert!(
            LoadAverage::SCRIPT.contains(&format!("sleep {}", LoadAverage::INTERVAL.as_secs()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn script_samples_this_machine() {
        use crate::ssh::line_stream;
        use crate::ssh::process;
        use futures::StreamExt as _;

        let mut lines = Box::pin(line_stream(|line| async move {
            process::run_lines("/bin/sh", ["-c", LoadAverage::SCRIPT], [], line).await?;
            Ok(())
        }));
        let line = futures::executor::block_on(lines.next()).unwrap().unwrap();
        assert!(LoadAverage::parse(&line).is_some(), "{line}");
    }
}
