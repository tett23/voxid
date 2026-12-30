use super::*;
use voxid::player::request::{HttpState, PlayerLink};
use voxid::rt_workgroup::{RtScheduleMode, RtScheduleOutcome};

fn status_of_build(build: &str) -> PlayerStatus {
    PlayerStatus {
        version: voxid::VERSION.to_string(),
        build: Some(build.to_string()),
        pid: 1,
        config_path: String::new(),
        config_revision: 0,
        link: PlayerLink::Connected,
        http: HttpState::Off,
        http_token: None,
        active_profile: None,
        loading: Vec::new(),
        faults: Vec::new(),
        unlocked_clips: 0,
        schedule: RtScheduleOutcome {
            mode: RtScheduleMode::Standard,
            fallback_reason: None,
        },
        missed_frames: 0,
        clipped_starts: 0,
        late_switches: 0,
        last_error: None,
    }
}

/// A service of another build comes back as it was, so it is not stopped again and again.
#[test]
fn adr0262_a_player_that_comes_back_with_its_build_is_left_alone() {
    let dir = std::env::temp_dir().join(format!("vx262d-{}", std::process::id()));
    let program = std::env::current_exe().unwrap();
    let client = PlayerClient::new(&dir.join("config.toml"), &dir).with_program(program);
    let mut desk = PlayerDesk::new(client, PlayerConfig::default());
    // It is `None` for as long as a replacement is under way.
    desk.take_in(JobResult::Status(Ok(status_of_build("service"))));
    assert!(desk.next_replace_at.is_none());
    desk.take_in(JobResult::Replaced(Ok(Replacement::Replaced)));

    desk.next_replace_at = Some(Instant::now());
    desk.take_in(JobResult::Status(Ok(status_of_build("service"))));
    assert!(desk.next_replace_at.is_some(), "it is stopped again");
    let notice = desk.news.notice.take().unwrap();
    assert!(notice.contains("voxid player install"), "{notice}");
    desk.take_in(JobResult::Status(Ok(status_of_build("service"))));
    assert!(desk.news.notice.is_none(), "it is told once");

    // Yet another build is looked at anew.
    desk.take_in(JobResult::Status(Ok(status_of_build("next"))));
    assert!(desk.next_replace_at.is_none());
}
