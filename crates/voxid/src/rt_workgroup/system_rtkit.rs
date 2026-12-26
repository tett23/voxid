//! System-bus transport for the Linux timer thread's one-time RTKit setup.

use std::future::Future;
use std::time::{Duration, Instant};

use super::{RtKitClient, RtKitLimits, RtScheduleError, RttimeLimit};

const SERVICE: &str = "org.freedesktop.RealtimeKit1";
const OBJECT: &str = "/org/freedesktop/RealtimeKit1";
const REALTIME_ACTION: &str = "org.freedesktop.RealtimeKit1.acquire-real-time";
const HIGH_PRIORITY_ACTION: &str = "org.freedesktop.RealtimeKit1.acquire-high-priority";
const STARTUP_BUDGET: Duration = Duration::from_millis(250);
pub(super) const TIMEOUT: RtScheduleError = RtScheduleError::OsError(libc::ETIMEDOUT);

pub(super) struct SystemRtKitClient {
    deadline: Instant,
    connection: Option<zbus::Connection>,
}

impl SystemRtKitClient {
    pub(super) fn new() -> Self {
        Self {
            deadline: Instant::now() + STARTUP_BUDGET,
            connection: None,
        }
    }

    fn property<T>(&self, name: &str) -> Result<T, RtScheduleError>
    where
        T: TryFrom<zbus::OwnedVariant>,
        T::Error: Into<zbus::Error>,
    {
        let connection = self
            .connection
            .as_ref()
            .ok_or(RtScheduleError::DeviceUnavailable)?;
        let reply = wait_until(
            self.deadline,
            name,
            connection.call_method(
                Some(SERVICE),
                OBJECT,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(SERVICE, name),
            ),
        )?;
        decode_property(&reply).map_err(|err| failed(name, &err))
    }

    fn request<B>(&self, method: &str, body: &B) -> Result<(), RtScheduleError>
    where
        B: serde::Serialize + zbus::DynamicType,
    {
        let connection = self
            .connection
            .as_ref()
            .ok_or(RtScheduleError::DeviceUnavailable)?;
        let reply = wait_until(
            self.deadline,
            method,
            connection.call_method(Some(SERVICE), OBJECT, Some(SERVICE), method, body),
        )?;
        reply
            .body()
            .deserialize::<()>()
            .map_err(|err| failed(method, &err))
    }
}

fn decode_property<T>(reply: &zbus::Message) -> zbus::Result<T>
where
    T: TryFrom<zbus::OwnedVariant>,
    T::Error: Into<zbus::Error>,
{
    T::try_from(reply.body().deserialize::<zbus::OwnedVariant>()?).map_err(Into::into)
}

fn failed(stage: &str, err: &dyn std::fmt::Display) -> RtScheduleError {
    let action = if stage == "MakeThreadHighPriority" {
        HIGH_PRIORITY_ACTION
    } else {
        REALTIME_ACTION
    };
    eprintln!("voxid rtkit: stage={stage} service={SERVICE} action={action} error={err}");
    RtScheduleError::DeviceUnavailable
}

async fn before_deadline<T>(deadline: Instant, operation: impl Future<Output = T>) -> Option<T> {
    if Instant::now() >= deadline {
        return None;
    }
    futures_lite::future::or(
        async {
            async_io::Timer::at(deadline).await;
            None
        },
        async { Some(operation.await) },
    )
    .await
}

fn wait_until<T>(
    deadline: Instant,
    stage: &str,
    operation: impl Future<Output = zbus::Result<T>>,
) -> Result<T, RtScheduleError> {
    match futures_lite::future::block_on(before_deadline(deadline, operation)) {
        Some(result) => result.map_err(|err| failed(stage, &err)),
        None => {
            eprintln!("voxid rtkit: stage={stage} error=deadline_exceeded");
            Err(TIMEOUT)
        }
    }
}

fn last_os_error() -> RtScheduleError {
    RtScheduleError::OsError(
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO),
    )
}

impl RtKitClient for SystemRtKitClient {
    fn limits(&mut self) -> Result<RtKitLimits, RtScheduleError> {
        self.connection = Some(wait_until(
            self.deadline,
            "system_bus",
            zbus::Connection::system(),
        )?);
        let max_realtime_priority: i32 = self.property("MaxRealtimePriority")?;
        let min_nice_level: i32 = self.property("MinNiceLevel")?;
        let rttime_usec_max: i64 = self.property("RTTimeUSecMax")?;
        Ok(RtKitLimits {
            max_realtime_priority: u32::try_from(max_realtime_priority)
                .ok()
                .filter(|priority| *priority <= 99)
                .ok_or_else(|| failed("MaxRealtimePriority", &max_realtime_priority))?,
            min_nice_level: (-20..=19)
                .contains(&min_nice_level)
                .then_some(min_nice_level)
                .ok_or_else(|| failed("MinNiceLevel", &min_nice_level))?,
            rttime_usec_max: u64::try_from(rttime_usec_max)
                .map_err(|err| failed("RTTimeUSecMax", &err))?,
        })
    }

    #[allow(
        clippy::unnecessary_cast,
        reason = "libc::rlim_t varies with Linux ABI"
    )]
    fn get_rlimit_rttime(&self) -> Result<RttimeLimit, RtScheduleError> {
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: getrlimit fills the provided struct on success.
        if unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, limit.as_mut_ptr()) } != 0 {
            return Err(last_os_error());
        }
        // SAFETY: successful getrlimit initialized both fields.
        let limit = unsafe { limit.assume_init() };
        let finite = |value| {
            if value == libc::RLIM_INFINITY {
                None
            } else {
                Some(value as u64)
            }
        };
        Ok(RttimeLimit {
            soft_usec: finite(limit.rlim_cur),
            hard_usec: finite(limit.rlim_max),
        })
    }

    fn set_rlimit_rttime_soft(&mut self, _: u64) -> Result<(), RtScheduleError> {
        // This path uses the inherited process limits without changing them.
        Err(RtScheduleError::UnsupportedPlatform)
    }

    fn get_thread_nice(&self) -> Result<i32, RtScheduleError> {
        // SAFETY: errno points to this thread's writable errno slot, and getpriority
        // with id 0 applies to the calling thread. -1 is also a valid nice value.
        unsafe {
            *libc::__errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, 0);
            if nice == -1 && *libc::__errno_location() != 0 {
                return Err(last_os_error());
            }
            Ok(nice)
        }
    }

    fn set_thread_nice(&mut self, nice_level: i32) -> Result<(), RtScheduleError> {
        // SAFETY: setpriority with PRIO_PROCESS and id 0 applies to the calling thread.
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice_level) } == 0 {
            Ok(())
        } else {
            Err(last_os_error())
        }
    }

    fn make_thread_realtime(&mut self, tid: u64, priority: u32) -> Result<(), RtScheduleError> {
        self.request("MakeThreadRealtime", &(tid, priority))
    }

    fn make_thread_high_priority(
        &mut self,
        tid: u64,
        nice_level: i32,
    ) -> Result<(), RtScheduleError> {
        self.request("MakeThreadHighPriority", &(tid, nice_level))
    }

    fn finish_startup(&mut self) {
        self.connection.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::future::pending;

    #[test]
    fn adr0268_a2_property_replies_require_exact_variant_types() {
        let request = zbus::Message::method_call(OBJECT, "Get")
            .build(&())
            .unwrap();
        let reply = |value: zbus::Variant<'_>| {
            zbus::Message::method_return(&request.header())
                .build(&value)
                .unwrap()
        };
        assert_eq!(decode_property::<i32>(&reply(20_i32.into())).unwrap(), 20);
        assert_eq!(
            decode_property::<i64>(&reply(100_000_i64.into())).unwrap(),
            100_000
        );
        assert!(decode_property::<i64>(&reply(100_000_i32.into())).is_err());
        assert!(decode_property::<i32>(&reply(20_u32.into())).is_err());
        let empty = zbus::Message::method_return(&request.header())
            .build(&())
            .unwrap();
        empty.body().deserialize::<()>().unwrap();
    }

    #[test]
    fn adr0268_i2_a2_expired_deadline_does_not_poll_operation() {
        let expired = Instant::now();
        let polled = Cell::new(false);
        for stage in ["connection", "authentication", "properties", "reply"] {
            let result = futures_lite::future::block_on(before_deadline(expired, async {
                polled.set(true);
            }));
            assert_eq!(result, None, "{stage}");
            assert!(!polled.get(), "{stage}");
        }
    }

    #[test]
    fn adr0268_i2_a2_pending_operation_cannot_extend_deadline() {
        let ample = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            futures_lite::future::block_on(before_deadline(ample, async { 1 })),
            Some(1)
        );
        let deadline = Instant::now() + Duration::from_millis(20);
        assert_eq!(
            futures_lite::future::block_on(before_deadline(deadline, pending::<()>())),
            None
        );
        assert_eq!(
            futures_lite::future::block_on(before_deadline(deadline, async {})),
            None
        );
    }
}
