//! Decides when the streams of lost devices are closed and when missing devices are opened again
//! (root ADR 0259). Time and device states come in as arguments; nothing here calls CoreAudio.

use std::time::{Duration, Instant};

use crate::engine::FaultedSourceKind;
use crate::io::{AbsentDevice, DeviceKey, OpenDevice, UsableDevices};

/// Losses that follow each other within this time are handled together.
const LOSS_QUIET_TIME: Duration = Duration::from_secs(1);
/// Longest wait after the first loss, also when more losses keep coming.
const LOSS_MAX_WAIT: Duration = Duration::from_secs(3);
/// How long a device must stay usable before it is opened again.
const MIN_STAY: Duration = Duration::from_secs(1);
/// Upper limit of that time for a device that keeps disappearing.
const MAX_STAY: Duration = Duration::from_secs(16);
/// A device that worked this long after it was reopened counts as stable again.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// Wait before another attempt when a present device could not be opened.
const MIN_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);

/// What the engine host has to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeviceAction {
    /// Close these lost inputs and extra outputs.
    Close(Vec<DeviceKey>),
    /// Restart all I/O because the master output was lost.
    RestartAfterLoss,
    /// Restart all I/O because the master output can be used again.
    RestartAfterReturn,
    /// Open these inputs and extra outputs.
    Reopen(Vec<DeviceKey>),
}

/// A change of the missing devices that a restart or a new configuration caused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeviceChange {
    Missing(AbsentDevice),
    Reopened(ReopenedDevice),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReopenedDevice {
    pub(super) key: DeviceKey,
    pub(super) uid: Option<String>,
    pub(super) missing_for: Duration,
}

/// Losses whose streams are still open.
#[derive(Debug)]
struct OpenLosses {
    first_at: Instant,
    last_at: Instant,
    keys: Vec<DeviceKey>,
}

#[derive(Debug)]
struct MissingDevice {
    key: DeviceKey,
    uid: Option<String>,
    reason: String,
    since: Instant,
    usable_since: Option<Instant>,
    /// How long it must stay usable.
    stay: Duration,
    stayed: bool,
    being_opened: bool,
    retry: Option<Retry>,
}

#[derive(Debug, Clone, Copy)]
struct Retry {
    at: Instant,
    delay: Duration,
}

impl MissingDevice {
    fn new(key: DeviceKey, uid: Option<String>, reason: String, since: Instant) -> Self {
        Self {
            key,
            uid,
            reason,
            since,
            usable_since: None,
            stay: MIN_STAY,
            stayed: false,
            being_opened: false,
            retry: None,
        }
    }

    /// A device chosen by UID, or once opened as `System Default`, waits for that UID only.
    fn is_usable(&self, devices: &UsableDevices) -> bool {
        match (&self.uid, self.key.kind) {
            (Some(uid), _) => devices.uids.contains(uid),
            (None, FaultedSourceKind::Input) => devices.default_input.is_some(),
            (None, _) => devices.default_output.is_some(),
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.stayed && self.retry.is_none_or(|retry| now >= retry.at)
    }

    fn open_failed(&mut self, now: Instant) {
        self.being_opened = false;
        self.stayed = false;
        let delay = self
            .retry
            .map_or(MIN_RETRY, |retry| (retry.delay * 2).min(MAX_RETRY));
        self.retry = Some(Retry {
            at: now + delay,
            delay,
        });
    }
}

/// A device that was opened again less than [`STABLE_AFTER`] ago.
#[derive(Debug)]
struct RecentlyReopened {
    key: DeviceKey,
    at: Instant,
    stay: Duration,
}

/// State of the lost and missing devices.
#[derive(Debug, Default)]
pub(super) struct DeviceWatch {
    open_losses: Option<OpenLosses>,
    missing: Vec<MissingDevice>,
    recently_reopened: Vec<RecentlyReopened>,
}

impl DeviceWatch {
    pub(super) const fn has_missing_devices(&self) -> bool {
        !self.missing.is_empty()
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn is_missing(&self, id: &str) -> bool {
        self.missing.iter().any(|device| device.key.id == id)
    }

    /// Whether lost streams wait to be closed. AUHAL may still be moving them to another device,
    /// and its callbacks pause meanwhile.
    pub(super) const fn waits_to_close(&self) -> bool {
        self.open_losses.is_some()
    }

    /// An open stream lost its device.
    pub(super) fn lost(&mut self, now: Instant, key: DeviceKey, uid: Option<String>) {
        match &mut self.open_losses {
            Some(losses) => {
                losses.last_at = now;
                losses.keys.push(key.clone());
            }
            None => {
                self.open_losses = Some(OpenLosses {
                    first_at: now,
                    last_at: now,
                    keys: vec![key.clone()],
                });
            }
        }
        self.add_missing(MissingDevice::new(key, uid, String::new(), now));
    }

    fn add_missing(&mut self, mut device: MissingDevice) {
        if let Some(idx) = self
            .recently_reopened
            .iter()
            .position(|r| r.key == device.key)
        {
            let previous = self.recently_reopened.swap_remove(idx);
            if device.since.saturating_duration_since(previous.at) < STABLE_AFTER {
                device.stay = (previous.stay * 2).min(MAX_STAY);
            }
        }
        self.missing.retain(|m| m.key != device.key);
        self.missing.push(device);
    }

    /// Takes in the devices that were usable at `at`.
    pub(super) fn observe(&mut self, at: Instant, devices: &UsableDevices) {
        // An older observation says nothing about a device lost since then.
        for device in self.missing.iter_mut().filter(|m| m.since <= at) {
            if device.is_usable(devices) {
                let since = *device.usable_since.get_or_insert(at);
                device.stayed = at.saturating_duration_since(since) >= device.stay;
            } else {
                device.usable_since = None;
                device.stayed = false;
                device.retry = None;
            }
        }
    }

    /// Returns the next thing to do, at most once.
    pub(super) fn next_action(&mut self, now: Instant) -> Option<DeviceAction> {
        if let Some(losses) = &self.open_losses {
            let is_due = now.saturating_duration_since(losses.last_at) >= LOSS_QUIET_TIME
                || now.saturating_duration_since(losses.first_at) >= LOSS_MAX_WAIT;
            if !is_due {
                return None;
            }
            let keys = self.open_losses.take()?.keys;
            return Some(
                if keys
                    .iter()
                    .any(|k| k.kind == FaultedSourceKind::MasterOutput)
                {
                    DeviceAction::RestartAfterLoss
                } else {
                    DeviceAction::Close(keys)
                },
            );
        }
        let is_master = |m: &MissingDevice| m.key.kind == FaultedSourceKind::MasterOutput;
        let master_is_missing = self.missing.iter().any(is_master);
        if let Some(master) = self
            .missing
            .iter_mut()
            .find(|m| is_master(m) && m.is_due(now))
        {
            master.being_opened = true;
            master.stayed = false;
            return Some(DeviceAction::RestartAfterReturn);
        }
        // Extra outputs are fed by the callback of the master output.
        let due: Vec<DeviceKey> = self
            .missing
            .iter()
            .filter(|m| m.is_due(now))
            .filter(|m| !master_is_missing || m.key.kind == FaultedSourceKind::Input)
            .map(|m| m.key.clone())
            .collect();
        (!due.is_empty()).then_some(DeviceAction::Reopen(due))
    }

    /// The device of `key` is in use again.
    pub(super) fn reopened(&mut self, now: Instant, open: &OpenDevice) -> Option<ReopenedDevice> {
        let idx = self.missing.iter().position(|m| m.key == open.key)?;
        let device = self.missing.swap_remove(idx);
        self.recently_reopened.retain(|r| r.key != open.key);
        self.recently_reopened.push(RecentlyReopened {
            key: device.key.clone(),
            at: now,
            stay: device.stay,
        });
        Some(ReopenedDevice {
            key: device.key,
            uid: open.uid.clone(),
            missing_for: now.saturating_duration_since(device.since),
        })
    }

    /// Opening the present device of `key` failed. Returns whether the reason is a new one.
    pub(super) fn reopen_failed(&mut self, now: Instant, key: &DeviceKey, reason: &str) -> bool {
        let Some(device) = self.missing.iter_mut().find(|m| m.key == *key) else {
            return false;
        };
        device.open_failed(now);
        let is_new = device.reason != reason;
        device.reason = reason.to_string();
        is_new
    }

    /// Stops waiting for a device that waiting does not bring back.
    pub(super) fn give_up(&mut self, key: &DeviceKey) {
        self.missing.retain(|m| m.key != *key);
    }

    /// Rebuilds the missing devices after a restart or a change of the configuration.
    /// `absent` are the devices the driver cannot use now and `open` those it uses. A device
    /// that was turned off or replaced by another one is dropped without a change.
    pub(super) fn rebuild(
        &mut self,
        now: Instant,
        absent: Vec<AbsentDevice>,
        open: &[OpenDevice],
    ) -> Vec<DeviceChange> {
        if let Some(losses) = &mut self.open_losses {
            losses
                .keys
                .retain(|key| absent.iter().any(|a| a.still_open && a.key == *key));
            if losses.keys.is_empty() {
                self.open_losses = None;
            }
        }
        let mut changes: Vec<DeviceChange> = open
            .iter()
            .filter(|device| {
                self.missing
                    .iter()
                    .any(|m| m.key == device.key && (m.uid.is_none() || m.uid == device.uid))
            })
            .cloned()
            .collect::<Vec<_>>()
            .iter()
            .filter_map(|device| self.reopened(now, device))
            .map(DeviceChange::Reopened)
            .collect();
        self.missing
            .retain(|m| absent.iter().any(|a| a.key == m.key && a.uid == m.uid));
        for device in absent {
            let is_new_reason = match self.missing.iter_mut().find(|m| m.key == device.key) {
                Some(known) => {
                    if known.being_opened {
                        known.open_failed(now);
                    }
                    // The loss itself was reported already.
                    let is_new = known.reason != device.reason && !known.reason.is_empty();
                    known.reason.clone_from(&device.reason);
                    is_new
                }
                None => {
                    self.add_missing(MissingDevice::new(
                        device.key.clone(),
                        device.uid.clone(),
                        device.reason.clone(),
                        now,
                    ));
                    true
                }
            };
            if is_new_reason {
                changes.push(DeviceChange::Missing(device));
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADPHONES: &str = "AppleUSBAudioEngine:FOSTEX:HP-A4";
    const INTERFACE: &str = "AppleUSBAudioEngine:Steinberg:UR22mkII";

    fn master() -> DeviceKey {
        DeviceKey::new(FaultedSourceKind::MasterOutput, "out-1")
    }

    fn input() -> DeviceKey {
        DeviceKey::new(FaultedSourceKind::Input, "in-1")
    }

    fn extra_output() -> DeviceKey {
        DeviceKey::new(FaultedSourceKind::OutputBus, "out-2")
    }

    fn uid(uid: &str) -> Option<String> {
        Some(uid.to_string())
    }

    fn usable(uids: &[&str]) -> UsableDevices {
        UsableDevices {
            uids: uids.iter().map(ToString::to_string).collect(),
            // The OS always has some other default device.
            default_input: uid("BuiltInMicrophoneDevice"),
            default_output: uid("BuiltInSpeakerDevice"),
        }
    }

    fn absent(key: DeviceKey, uid: Option<String>) -> AbsentDevice {
        AbsentDevice {
            key,
            uid,
            reason: "no macOS device found".to_string(),
            still_open: false,
        }
    }

    fn open(key: DeviceKey, uid: &str) -> OpenDevice {
        OpenDevice {
            key,
            uid: Some(uid.to_string()),
        }
    }

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// A watch that waits for one input, missing since `t0`.
    fn waiting_input(t0: Instant) -> DeviceWatch {
        let mut watch = DeviceWatch::default();
        watch.rebuild(t0, vec![absent(input(), uid(INTERFACE))], &[]);
        watch
    }

    #[test]
    fn adr0259_i9_losses_are_grouped() {
        let t0 = Instant::now();

        // Two devices 0.2 s apart cause one restart, 1 s after the last one.
        let mut watch = DeviceWatch::default();
        watch.lost(t0, input(), uid(INTERFACE));
        watch.lost(t0 + ms(200), master(), uid(HEADPHONES));
        assert!(watch.waits_to_close());
        assert_eq!(watch.next_action(t0 + ms(1199)), None);
        assert_eq!(
            watch.next_action(t0 + ms(1200)),
            Some(DeviceAction::RestartAfterLoss)
        );
        assert_eq!(watch.next_action(t0 + ms(1201)), None);
        assert!(!watch.waits_to_close());

        // Without the master output only the lost streams are closed.
        let mut watch = DeviceWatch::default();
        watch.lost(t0, input(), uid(INTERFACE));
        watch.lost(t0, extra_output(), uid(HEADPHONES));
        assert_eq!(
            watch.next_action(t0 + ms(1000)),
            Some(DeviceAction::Close(vec![input(), extra_output()]))
        );

        // A loss every 0.9 s does not put it off beyond 3 s after the first one.
        let mut watch = DeviceWatch::default();
        for i in 0..4 {
            let at = t0 + ms(900 * i);
            assert_eq!(watch.next_action(at), None);
            watch.lost(
                at,
                DeviceKey::new(FaultedSourceKind::Input, &format!("in-{i}")),
                uid(INTERFACE),
            );
        }
        assert_eq!(watch.next_action(t0 + ms(2999)), None);
        assert!(matches!(
            watch.next_action(t0 + ms(3000)),
            Some(DeviceAction::Close(keys)) if keys.len() == 4
        ));

        // coreaudiod restarts all I/O while the loss waits: the same loss causes no second one.
        let mut watch = DeviceWatch::default();
        watch.lost(t0, master(), uid(HEADPHONES));
        watch.rebuild(t0 + ms(600), vec![absent(master(), uid(HEADPHONES))], &[]);
        assert!(!watch.waits_to_close());
        assert_eq!(watch.next_action(t0 + ms(5000)), None);

        // A change of another device leaves the lost stream open, so it still has to be closed.
        let mut watch = DeviceWatch::default();
        watch.lost(t0, input(), uid(INTERFACE));
        let mut still_open = absent(input(), uid(INTERFACE));
        still_open.still_open = true;
        watch.rebuild(
            t0 + ms(500),
            vec![still_open],
            &[open(master(), HEADPHONES)],
        );
        assert_eq!(
            watch.next_action(t0 + ms(1000)),
            Some(DeviceAction::Close(vec![input()]))
        );
    }

    #[test]
    fn adr0259_i10_device_is_reopened_after_it_stays() {
        let t0 = Instant::now();
        let reopen = Some(DeviceAction::Reopen(vec![input()]));

        // 0.9 s is too short, and the time starts again when the device comes back.
        let mut watch = waiting_input(t0);
        watch.observe(t0 + ms(1000), &usable(&[INTERFACE]));
        watch.observe(t0 + ms(1900), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(t0 + ms(2100)), None);
        watch.observe(t0 + ms(2100), &usable(&[]));
        watch.observe(t0 + ms(2600), &usable(&[INTERFACE]));
        watch.observe(t0 + ms(3599), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(t0 + ms(3599)), None);
        watch.observe(t0 + ms(3600), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(t0 + ms(3600)), reopen);

        // A present device that does not open is tried again after 2, 4, ... 60 s.
        let mut now = t0 + ms(3600);
        for (attempt, delay) in [2, 4, 8, 16, 32, 60, 60].into_iter().enumerate() {
            assert_eq!(
                watch.reopen_failed(now, &input(), "stream open failed"),
                attempt == 0,
                "only a new reason is reported"
            );
            now += Duration::from_secs(delay);
            watch.observe(now - ms(1), &usable(&[INTERFACE]));
            assert_eq!(watch.next_action(now - ms(1)), None, "delay {delay}");
            assert_eq!(watch.next_action(now), reopen, "delay {delay}");
        }

        // A device lost within 60 s after reopening has to stay longer each time, up to 16 s.
        let mut watch = waiting_input(t0);
        let mut now = t0;
        for stay in [2, 4, 8, 16, 16] {
            assert!(watch.reopened(now, &open(input(), INTERFACE)).is_some());
            assert!(!watch.has_missing_devices());
            now += Duration::from_secs(10);
            watch.lost(now, input(), uid(INTERFACE));
            now += Duration::from_secs(1);
            assert!(matches!(
                watch.next_action(now),
                Some(DeviceAction::Close(_))
            ));
            watch.observe(now, &usable(&[INTERFACE]));
            now += Duration::from_secs(stay);
            watch.observe(now - ms(1), &usable(&[INTERFACE]));
            assert_eq!(watch.next_action(now), None, "stay {stay}");
            watch.observe(now, &usable(&[INTERFACE]));
            assert_eq!(watch.next_action(now), reopen, "stay {stay}");
        }
        // 60 s without a loss bring back 1 s.
        assert!(watch.reopened(now, &open(input(), INTERFACE)).is_some());
        now += Duration::from_secs(60);
        watch.lost(now, input(), uid(INTERFACE));
        now += Duration::from_secs(1);
        let _ = watch.next_action(now);
        watch.observe(now, &usable(&[INTERFACE]));
        watch.observe(now + ms(1000), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(now + ms(1000)), reopen);

        // It keeps waiting, however long the device is away.
        let mut watch = waiting_input(t0);
        let later = t0 + Duration::from_secs(30 * 24 * 3600);
        watch.observe(later - ms(500), &usable(&[]));
        watch.observe(later, &usable(&[INTERFACE]));
        watch.observe(later + ms(1000), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(later + ms(1000)), reopen);

        // Extra outputs wait for the master output; a restart opens them together.
        let mut watch = DeviceWatch::default();
        watch.rebuild(
            t0,
            vec![
                absent(master(), uid(HEADPHONES)),
                absent(extra_output(), uid(INTERFACE)),
            ],
            &[],
        );
        watch.observe(t0, &usable(&[INTERFACE]));
        watch.observe(t0 + ms(1000), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(t0 + ms(1000)), None);
        watch.observe(t0 + ms(1500), &usable(&[INTERFACE, HEADPHONES]));
        watch.observe(t0 + ms(2500), &usable(&[INTERFACE, HEADPHONES]));
        assert_eq!(
            watch.next_action(t0 + ms(2500)),
            Some(DeviceAction::RestartAfterReturn)
        );
        // The restart did not open the master output: the next attempt waits 2 s.
        let still_absent = || vec![absent(master(), uid(HEADPHONES))];
        watch.rebuild(t0 + ms(3000), still_absent(), &[]);
        watch.observe(t0 + ms(4999), &usable(&[HEADPHONES]));
        assert_eq!(watch.next_action(t0 + ms(4999)), None);
        assert_eq!(
            watch.next_action(t0 + ms(5000)),
            Some(DeviceAction::RestartAfterReturn)
        );
    }

    #[test]
    fn adr0259_i7_other_devices_never_match_a_uid() {
        let t0 = Instant::now();
        let observe_for_an_hour = |watch: &mut DeviceWatch, devices: &UsableDevices| {
            for i in 0..7200 {
                let at = t0 + ms(500 * i);
                watch.observe(at, devices);
                assert_eq!(watch.next_action(at), None);
            }
        };

        // Chosen by UID, or `System Default` opened before: the driver reports that UID.
        for key in [master(), input(), extra_output()] {
            let mut watch = DeviceWatch::default();
            watch.rebuild(t0, vec![absent(key, uid(HEADPHONES))], &[]);
            observe_for_an_hour(&mut watch, &usable(&[INTERFACE, "BuiltInSpeakerDevice"]));
        }

        // `System Default` that was never opened takes the default device of its direction.
        for (key, expected) in [
            (master(), DeviceAction::RestartAfterReturn),
            (input(), DeviceAction::Reopen(vec![input()])),
        ] {
            let mut watch = DeviceWatch::default();
            watch.rebuild(t0, vec![absent(key.clone(), None)], &[]);
            let mut no_default = usable(&["other"]);
            if key.kind == FaultedSourceKind::Input {
                no_default.default_input = None;
            } else {
                no_default.default_output = None;
            }
            observe_for_an_hour(&mut watch, &no_default);
            let later = t0 + Duration::from_secs(3600);
            watch.observe(later, &usable(&[]));
            watch.observe(later + ms(1000), &usable(&[]));
            assert_eq!(watch.next_action(later + ms(1000)), Some(expected));
        }
    }

    #[test]
    fn adr0259_i10_i11_config_changes_rebuild_the_missing_list() {
        let t0 = Instant::now();
        let mut watch = DeviceWatch::default();
        let changes = watch.rebuild(
            t0,
            vec![
                absent(input(), uid(INTERFACE)),
                absent(extra_output(), uid(HEADPHONES)),
            ],
            &[open(master(), "speakers")],
        );
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(matches!(&changes[0], DeviceChange::Missing(d) if d.key == input()));

        // Nothing changed for these devices: no new lines, and the time already waited counts.
        watch.observe(t0 + ms(500), &usable(&[INTERFACE]));
        let changes = watch.rebuild(
            t0 + ms(700),
            vec![
                absent(input(), uid(INTERFACE)),
                absent(extra_output(), uid(HEADPHONES)),
            ],
            &[open(master(), "speakers")],
        );
        assert_eq!(changes, []);
        watch.observe(t0 + ms(1500), &usable(&[INTERFACE]));
        assert_eq!(
            watch.next_action(t0 + ms(1500)),
            Some(DeviceAction::Reopen(vec![input()]))
        );

        // The input was turned off and the output came back.
        let changes = watch.rebuild(
            t0 + ms(2000),
            Vec::new(),
            &[open(master(), "speakers"), open(extra_output(), HEADPHONES)],
        );
        assert_eq!(
            changes,
            [DeviceChange::Reopened(ReopenedDevice {
                key: extra_output(),
                uid: uid(HEADPHONES),
                missing_for: ms(2000),
            })]
        );
        assert!(!watch.has_missing_devices());

        // Set to another device that opened: nothing is waited for, and nothing came back.
        let mut watch = waiting_input(t0);
        let changes = watch.rebuild(t0 + ms(500), Vec::new(), &[open(input(), "other")]);
        assert_eq!(changes, []);
        assert!(!watch.has_missing_devices());

        // Set to another missing device: only that one is waited for.
        let mut watch = waiting_input(t0);
        watch.observe(t0, &usable(&[INTERFACE]));
        watch.rebuild(t0 + ms(500), vec![absent(input(), uid("other"))], &[]);
        watch.observe(t0 + ms(1000), &usable(&[INTERFACE]));
        watch.observe(t0 + ms(2000), &usable(&[INTERFACE]));
        assert_eq!(watch.next_action(t0 + ms(2000)), None);
        watch.observe(t0 + ms(2500), &usable(&["other"]));
        watch.observe(t0 + ms(3500), &usable(&["other"]));
        assert!(watch.next_action(t0 + ms(3500)).is_some());
    }

    /// The three disappearances of 2026-12-26 in the ADR, in ms after 03:31:00. The ADR gives
    /// the second and third return of the interface only as "between 3.4 s and 8.8 s".
    #[test]
    fn adr0259_i9_i10_login_of_2026_12_26() {
        const STEP: u64 = 10;
        const RESTART: u64 = 4000;
        let headphones_away = [(9_760, 18_357), (114_000, 124_400), (179_000, 192_600)];
        let interface_away = [(9_788, 13_174), (114_028, 122_828), (179_028, 184_028)];
        let is_away =
            |away: &[(u64, u64)], at: u64| away.iter().any(|&(from, to)| at >= from && at < to);

        let t0 = Instant::now();
        let mut watch = DeviceWatch::default();
        let mut in_use = vec![master(), input()];
        let mut lost = Vec::new();
        let mut restart_done_at = None;
        let mut restarts = Vec::new();
        let mut reopened = Vec::new();
        for at in (0..240_000).step_by(STEP as usize) {
            let now = t0 + ms(at);
            let away = |key: &DeviceKey| {
                if *key == master() {
                    is_away(&headphones_away, at)
                } else {
                    is_away(&interface_away, at)
                }
            };
            let device_uid = |key: &DeviceKey| {
                uid(if *key == master() {
                    HEADPHONES
                } else {
                    INTERFACE
                })
            };
            if at % 500 == 0 {
                let present: Vec<&str> = [(HEADPHONES, master()), (INTERFACE, input())]
                    .iter()
                    .filter(|(_, key)| !away(key))
                    .map(|(uid, _)| *uid)
                    .collect();
                watch.observe(now, &usable(&present));
            }
            // The restart runs on another thread; meanwhile the loop has no driver.
            if let Some(done_at) = restart_done_at {
                if at < done_at {
                    continue;
                }
                restart_done_at = None;
                let (gone, present): (Vec<_>, Vec<_>) =
                    [master(), input()].into_iter().partition(&away);
                for change in watch.rebuild(
                    now,
                    gone.into_iter()
                        .map(|key| absent(key.clone(), device_uid(&key)))
                        .collect(),
                    &present
                        .iter()
                        .map(|key| OpenDevice {
                            key: key.clone(),
                            uid: device_uid(key),
                        })
                        .collect::<Vec<_>>(),
                ) {
                    if let DeviceChange::Reopened(device) = change {
                        reopened.push((device.key, at));
                    }
                }
                in_use = present;
                lost.clear();
            }
            for key in in_use.iter().filter(|key| away(key)) {
                if !lost.contains(key) {
                    lost.push(key.clone());
                    watch.lost(now, key.clone(), device_uid(key));
                }
            }
            match watch.next_action(now) {
                Some(DeviceAction::RestartAfterLoss | DeviceAction::RestartAfterReturn) => {
                    restarts.push(at);
                    restart_done_at = Some(at + RESTART);
                }
                Some(DeviceAction::Reopen(keys)) => {
                    for key in keys {
                        assert!(!away(&key), "{key:?} opened while away at {at}");
                        assert!(watch.reopened(now, &open(key.clone(), INTERFACE)).is_some());
                        reopened.push((key.clone(), at));
                        in_use.push(key);
                    }
                }
                Some(DeviceAction::Close(keys)) => panic!("the master output is lost: {keys:?}"),
                None => {}
            }
        }

        assert!(!watch.has_missing_devices());
        for (key, away) in [(master(), headphones_away), (input(), interface_away)] {
            let times: Vec<u64> = reopened
                .iter()
                .filter(|(k, _)| *k == key)
                .map(|(_, at)| *at)
                .collect();
            assert_eq!(times.len(), 3, "{key:?}: {times:?}");
            for (reopened_at, (_, back_at)) in times.iter().zip(away) {
                assert!(*reopened_at > back_at, "{key:?}: {times:?}");
            }
        }
        // Each time once for the loss and once for the return.
        assert_eq!(restarts.len(), 6, "{restarts:?}");
        // The third time comes within 60 s after the second return, so it takes 2 s.
        let waits: Vec<u64> = restarts
            .chunks(2)
            .zip(headphones_away)
            .map(|(pair, (_, back_at))| pair[1] - back_at)
            .collect();
        assert!((1000..1600).contains(&waits[0]), "{waits:?}");
        assert!((1000..1600).contains(&waits[1]), "{waits:?}");
        assert!((2000..2600).contains(&waits[2]), "{waits:?}");
    }
}
