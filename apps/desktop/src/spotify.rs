//! Linked-account playback, independent of local game detection or Spotify IPC.
use client_core::auth::Failure;
use discord_api::spotify::PollOutcome;
use discord_protocol::spotify::Activity;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Notify, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NextStep {
	/// Active Spotify connection found: keep polling after this delay.
	PollAfter(Duration),
	/// No Spotify connection (or initial check failed): stop periodic polling until refreshed.
	WaitForRefresh,
	/// Connection ended.
	Stop,
}

fn next_step(
	has_connection: bool,
	result: &Result<PollOutcome, Failure>,
	stopped: bool,
	delay: Duration,
) -> (bool, NextStep) {
	if stopped {
		return (false, NextStep::Stop);
	}
	match result {
		Ok(PollOutcome::Connected(_)) => (true, NextStep::PollAfter(delay)),
		Ok(PollOutcome::NoConnection) => (false, NextStep::WaitForRefresh),
		Err(Failure::ServiceBlocked) => (has_connection, NextStep::WaitForRefresh),
		Err(failure) if failure.ends_session() => (false, NextStep::Stop),
		Err(_) if has_connection => (true, NextStep::PollAfter(delay)),
		Err(_) => (false, NextStep::WaitForRefresh),
	}
}

pub async fn run(
	api: Arc<discord_api::DiscordApi>,
	user: model::Id,
	mut presence: watch::Receiver<model::OwnPresence>,
	activity: watch::Sender<Option<Activity>>,
	refresh: Arc<Notify>,
	ctx: eframe::egui::Context,
) {
	let Ok(mut playback) = discord_api::spotify::Playback::new() else {
		return;
	};
	let mut has_connection = false;
	loop {
		if api.stopped() {
			publish(&activity, None, &ctx);
			return;
		}
		if presence.borrow_and_update().status == model::PresenceStatus::Invisible {
			publish(&activity, None, &ctx);
			playback.clear_token();
			tokio::select! {
				changed = presence.changed() => {
					if changed.is_err() {
						return;
					}
				}
				() = refresh.notified() => {}
			}
			continue;
		}
		// Let the next track arrive before replacing the current activity.
		// A zero timeout at track end used to cancel the poll and clear presence.
		let deadline = poll_timeout(remaining(&activity));
		let result = tokio::select! {
			biased;
			changed = presence.changed() => {
				if changed.is_err() { publish(&activity, None, &ctx); return; }
				continue;
			}
			result = tokio::time::timeout(deadline, playback.poll_status(&api, user)) => {
				result.unwrap_or(Err(Failure::Network))
			}
		};
		let next_activity = match &result {
			Ok(PollOutcome::Connected(current)) => current.as_deref().cloned(),
			_ => None,
		};
		publish(&activity, next_activity, &ctx);
		let delay = remaining(&activity).clamp(Duration::from_secs(1), Duration::from_secs(15));
		let (connected, step) = next_step(has_connection, &result, api.stopped(), delay);
		has_connection = connected;
		match step {
			NextStep::Stop => return,
			NextStep::WaitForRefresh => loop {
				// Stay quiet until the user refreshes/changes Connections (or signs out).
				tokio::select! {
					() = refresh.notified() => break,
					changed = presence.changed() => {
						if changed.is_err() { return; }
						if presence.borrow_and_update().status == model::PresenceStatus::Invisible {
							playback.clear_token();
						}
					}
				}
			},
			NextStep::PollAfter(delay) => {
				tokio::select! {
					changed = presence.changed() => {
						if changed.is_err() { publish(&activity, None, &ctx); return; }
					}
					() = refresh.notified() => {}
					_ = tokio::time::sleep(delay) => {}
				}
			}
		}
	}
}

fn remaining(activity: &watch::Sender<Option<Activity>>) -> Duration {
	let now = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.unwrap_or_default()
		.as_millis();
	activity
		.borrow()
		.as_ref()
		.and_then(|a| a.timestamps.end)
		.map_or(Duration::from_secs(30), |end| {
			Duration::from_millis(end.saturating_sub(now.min(u64::MAX as u128) as u64))
		})
}

fn publish(
	sender: &watch::Sender<Option<Activity>>,
	next: Option<Activity>,
	ctx: &eframe::egui::Context,
) {
	if sender.send_if_modified(|current| {
		if *current == next {
			return false;
		}
		*current = next;
		true
	}) {
		ctx.request_repaint();
	}
}

fn poll_timeout(remaining: Duration) -> Duration {
	remaining.clamp(Duration::from_secs(10), Duration::from_secs(30))
}

#[cfg(all(debug_assertions, feature = "demo"))]
pub fn debug_check() {
	for remaining in [
		Duration::ZERO,
		Duration::from_millis(1),
		Duration::from_secs(5),
	] {
		assert_eq!(poll_timeout(remaining), Duration::from_secs(10));
	}
	assert_eq!(
		poll_timeout(Duration::from_secs(90)),
		Duration::from_secs(30)
	);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn stops_polling_when_no_spotify_connection_exists() {
		let delay = Duration::from_secs(15);
		assert_eq!(
			next_step(false, &Ok(PollOutcome::NoConnection), false, delay),
			(false, NextStep::WaitForRefresh)
		);
		assert_eq!(
			next_step(true, &Ok(PollOutcome::NoConnection), false, delay),
			(false, NextStep::WaitForRefresh)
		);
		assert_eq!(
			next_step(false, &Ok(PollOutcome::Connected(None)), false, delay),
			(true, NextStep::PollAfter(delay))
		);
		assert_eq!(
			next_step(false, &Err(Failure::Network), false, delay),
			(false, NextStep::WaitForRefresh)
		);
		assert_eq!(
			next_step(true, &Err(Failure::Network), false, delay),
			(true, NextStep::PollAfter(delay))
		);
		assert_eq!(
			next_step(true, &Err(Failure::ServiceBlocked), false, delay),
			(true, NextStep::WaitForRefresh)
		);
		assert_eq!(
			next_step(false, &Err(Failure::ServiceBlocked), false, delay),
			(false, NextStep::WaitForRefresh)
		);
		assert_eq!(
			next_step(true, &Err(Failure::Expired), false, delay),
			(false, NextStep::Stop)
		);
		assert_eq!(
			next_step(true, &Ok(PollOutcome::Connected(None)), true, delay),
			(false, NextStep::Stop)
		);
	}
}
