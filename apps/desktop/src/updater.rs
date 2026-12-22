//! Credential-free release updates. Work and filesystem access stay off the UI thread.
use eframe::egui;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
	path::PathBuf,
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicU64, Ordering},
		mpsc,
	},
	time::{Duration, Instant},
};
use tokio::runtime::Runtime;

mod delta;
mod install;

const RELEASES: &str = "https://api.github.com/repos/MyMasha/MashCord/releases";
const MAX_METADATA: usize = 2 * 1024 * 1024;
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const LOG_RELEASES: usize = 30;
const LOG_NOTES: usize = 16 * 1024;
const LOG_ITEMS: usize = 60;

#[derive(Clone, Deserialize)]
struct Asset {
	name: String,
	browser_download_url: String,
	size: u64,
}
#[derive(Clone, Deserialize)]
struct Release {
	tag_name: String,
	draft: bool,
	prerelease: bool,
	assets: Vec<Asset>,
	#[serde(default)]
	published_at: Option<String>,
	#[serde(default)]
	body: Option<String>,
}
#[derive(Clone)]
struct Package {
	version: String,
	// `None` on an installation with no in-app installer: the version is still reported,
	// but there is nothing here to download.
	archive: Option<Asset>,
	checksums: Option<Asset>,
	zsync: Option<Asset>,
}
struct Staged {
	directory: PathBuf,
	installation: PathBuf,
	digest: [u8; 32],
}
enum Outcome {
	Checked(Option<Package>, Vec<ui::updates::LogEntry>),
	Downloaded(Staged),
	Prepared(install::Prepared),
	Cleaned,
}
struct Job {
	receiver: mpsc::Receiver<Result<Outcome, String>>,
	cancel: Arc<AtomicBool>,
	progress: Arc<AtomicU64>,
	total: u64,
}
pub struct Updater {
	demo: bool,
	channel: Option<bool>,
	next_check: Instant,
	last_check: Option<Instant>,
	job: Option<Job>,
	package: Option<Package>,
	staged: Option<Staged>,
	cleanup_pending: Option<Staged>,
	status: String,
	armed: bool,
	helper: Option<install::Prepared>,
	close_requested: bool,
	auto_download: bool,
	demo_available: bool,
	demo_ready: bool,
	log: Option<Vec<ui::updates::LogEntry>>,
}
impl Updater {
	pub fn new(demo: bool) -> Self {
		Self {
			demo,
			channel: None,
			next_check: Instant::now(),
			last_check: None,
			job: None,
			package: None,
			staged: None,
			cleanup_pending: None,
			status: "Updates have not been checked yet.".into(),
			armed: false,
			helper: None,
			close_requested: false,
			auto_download: false,
			demo_available: false,
			demo_ready: false,
			log: None,
		}
	}

	/// Returns true only when a prepared restart should enter the normal close/draft gate.
	pub fn sync(
		&mut self,
		ctx: &egui::Context,
		runtime: &Runtime,
		view: &mut ui::updates::Updates,
		enabled: bool,
	) -> bool {
		let check = std::mem::take(&mut view.check_requested);
		let download = std::mem::take(&mut view.download_requested);
		let restart = std::mem::take(&mut view.restart_requested);
		if self.demo {
			if self.channel != Some(view.nightly) {
				self.demo_available = false;
				self.demo_ready = false;
			}
			self.channel = Some(view.nightly);
			if check {
				self.demo_available = true;
				view.log = demo_log();
				self.status =
					"Synthetic preview: MashCord 99.0.0 is available. No network request was made."
						.into();
			}
			if download && self.demo_available {
				self.demo_ready = true;
				self.status =
					"Synthetic preview: update ready to restart. No files were downloaded.".into();
			}
			if restart && self.demo_ready {
				self.status =
					"Synthetic preview: restart simulated. No installation was changed.".into();
			}
			view.status.clone_from(&self.status);
			view.available = self.demo_available;
			view.ready = self.demo_ready;
			view.busy = false;
			view.progress = None;
			view.supported = true;
			return false;
		}
		let supported = (cfg!(any(target_os = "macos", windows))
			&& cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
			&& !install::nix_session())
			|| (cfg!(target_arch = "x86_64") && install::appimage_session());
		view.supported = supported;
		view.flatpak = install::flatpak_session();
		let linux_cmd = install::linux_package_manager_update_command();
		if view.linux_update_cmd.as_deref() != linux_cmd {
			view.linux_update_cmd = linux_cmd.map(str::to_owned);
		}
		if !enabled {
			if let Some(job) = &self.job {
				job.cancel.store(true, Ordering::Relaxed);
			}
			view.busy = self.job.is_some();
			view.available = false;
			view.ready = false;
			view.progress = None;
			view.status = if cfg!(debug_assertions) {
				"Update checks are disabled in debug builds."
			} else {
				"Load update preferences or choose your update settings to enable checking."
			}
			.into();
			return false;
		}
		if self.channel != Some(view.nightly) {
			if let Some(job) = &self.job {
				job.cancel.store(true, Ordering::Relaxed);
			}
			self.channel = Some(view.nightly);
			self.package = None;
			self.auto_download = false;
			self.cancel_restart();
			self.discard_stage();
			self.next_check = Instant::now();
			self.last_check = None;
			self.status = "Updates have not been checked on this channel yet.".into();
			view.log.clear();
		}
		if let Some(job) = &self.job {
			match job.receiver.try_recv() {
				Ok(result) => {
					let cancelled = job.cancel.load(Ordering::Relaxed);
					self.job = None;
					if cancelled {
						match result {
							Ok(Outcome::Downloaded(stage)) => {
								self.cleanup_pending = Some(stage);
							}
							Ok(Outcome::Prepared(helper)) => {
								self.helper = Some(helper);
							}
							_ => {}
						}
					} else {
						match result {
							Ok(Outcome::Checked(package, log)) => {
								self.log = Some(log);
								self.status = package.as_ref().map_or_else(
									|| "MashCord is up to date on this channel.".into(),
									|p| {
										if install::flatpak_session() {
											format!(
												"MashCord {} is available. Update with `flatpak update` or your Software center.",
												p.version,
											)
										} else if install::nix_session() {
											format!(
												"MashCord {} is available. Update it through Nix.",
												p.version,
											)
										} else if let Some(cmd) =
											install::linux_package_manager_update_command()
										{
											format!(
												"MashCord {} is available. Run `{cmd}` to update.",
												p.version,
											)
										} else {
											format!("MashCord {} is available.", p.version)
										}
									},
								);
								self.package = package;
								self.auto_download = true;
							}
							Ok(Outcome::Downloaded(stage)) => {
								self.staged = Some(stage);
								self.status =
									"Update downloaded and verified. Restart when you are ready."
										.into();
							}
							Ok(Outcome::Cleaned) => {}
							Ok(Outcome::Prepared(helper)) => {
								self.helper = Some(helper);
								self.armed = true;
								self.close_requested = true;
								self.status =
									"Update ready. Close MashCord to install and restart.".into();
							}
							Err(error) => {
								self.auto_download = false;
								self.status = error;
								self.next_check = Instant::now() + CHECK_INTERVAL;
							}
						}
					}
				}
				Err(mpsc::TryRecvError::Disconnected) => {
					self.job = None;
					self.status = "The update worker stopped. Please try again.".into();
				}
				Err(mpsc::TryRecvError::Empty) => {}
			}
		}
		if self.job.is_none() {
			if let Some(stage) = self.cleanup_pending.take() {
				let helper = self.helper.take();
				self.start(runtime, ctx, 0, move |_, _| async move {
					tokio::task::spawn_blocking(move || {
						if let Some(helper) = helper {
							helper.stop();
						}
						install::cleanup(&stage.directory);
					})
					.await
					.map_err(|_| "Could not clear old update storage.".to_owned())?;
					Ok(Outcome::Cleaned)
				});
			} else if restart && self.staged.is_some() && !self.armed {
				let stage = self.staged.as_ref().expect("checked stage");
				let directory = stage.directory.clone();
				let installation = stage.installation.clone();
				let digest = stage.digest;
				let version = self.package.as_ref().map(|p| p.version.clone());
				let old_helper = self.helper.take();
				self.start(runtime, ctx, 0, move |cancel, _| async move {
					let helper = tokio::task::spawn_blocking(move || {
						if let Some(helper) = old_helper {
							helper.stop();
						}
						if cancel.load(Ordering::Relaxed) {
							return Err("Update cancelled.".into());
						}
						install::prepare_restart(
							&directory,
							&installation,
							version.as_deref(),
							&digest,
						)
					})
					.await
					.map_err(|_| "Could not prepare the update restart.".to_owned())??;
					Ok(Outcome::Prepared(helper))
				});
				self.status = "Preparing to restart…".into();
			} else if supported
				&& (download || (view.auto_update && self.auto_download))
				&& self.staged.is_none()
				&& let Some((package, total)) = self.package.as_ref().and_then(|pkg| {
					pkg.archive
						.as_ref()
						.map(|archive| (pkg.clone(), archive.size))
				}) {
				self.auto_download = false;
				self.status = format!("Downloading MashCord {}…", package.version);
				self.start(runtime, ctx, total, move |cancel, progress| {
					download_package(package, cancel, progress)
				});
			} else if self.staged.is_none() && (check || Instant::now() >= self.next_check) {
				if check
					&& self
						.last_check
						.is_some_and(|last| last.elapsed() < Duration::from_secs(60))
				{
					self.status = "Please wait one minute between update checks.".into();
				} else {
					self.last_check = Some(Instant::now());
					self.next_check = Instant::now() + CHECK_INTERVAL;
					let nightly = view.nightly;
					self.start(runtime, ctx, 0, move |cancel, _| async move {
						check_release(nightly, cancel)
							.await
							.map(|(package, log)| Outcome::Checked(package, log))
					});
					self.status = "Checking for updates…".into();
				}
			}
		}
		view.busy = self.job.is_some();
		view.progress = self.job.as_ref().filter(|job| job.total > 0).map(|job| {
			(job.progress.load(Ordering::Relaxed) as f64 / job.total as f64).min(1.0) as f32
		});
		view.available = self.package.is_some()
			|| self.staged.is_some()
			|| self.job.as_ref().is_some_and(|job| job.total > 0);
		view.ready = self.staged.is_some() && self.job.is_none();
		view.status.clone_from(&self.status);
		if let Some(log) = self.log.take() {
			view.log = log;
		}
		if self.job.as_ref().is_some_and(|job| job.total > 0) {
			ctx.request_repaint_after(Duration::from_millis(200));
		} else if self.job.is_none() && self.staged.is_none() {
			ctx.request_repaint_after(
				self.next_check
					.saturating_duration_since(Instant::now())
					.max(Duration::from_secs(1)),
			);
		}
		std::mem::take(&mut self.close_requested)
	}
	fn start<F, Fut>(&mut self, runtime: &Runtime, ctx: &egui::Context, total: u64, work: F)
	where
		F: FnOnce(Arc<AtomicBool>, Arc<AtomicU64>) -> Fut + Send + 'static,
		Fut: std::future::Future<Output = Result<Outcome, String>> + Send + 'static,
	{
		let (sender, receiver) = mpsc::sync_channel(1);
		let cancel = Arc::new(AtomicBool::new(false));
		let progress = Arc::new(AtomicU64::new(0));
		let worker_cancel = Arc::clone(&cancel);
		let worker_progress = Arc::clone(&progress);
		let ctx = ctx.clone();
		runtime.spawn(async move {
			let result = work(worker_cancel, worker_progress)
				.await
				.map_err(|error| format!("Update failed: {error}"));
			if let Err(mpsc::SendError(result)) = sender.send(result) {
				tokio::task::spawn_blocking(move || match result {
					Ok(Outcome::Downloaded(stage)) => install::cleanup(&stage.directory),
					Ok(Outcome::Prepared(helper)) => helper.stop(),
					_ => {}
				});
			}
			ctx.request_repaint();
		});
		self.job = Some(Job {
			receiver,
			cancel,
			progress,
			total,
		});
	}
	fn discard_stage(&mut self) {
		if let Some(stage) = self.staged.take() {
			self.cleanup_pending = Some(stage);
		}
	}

	pub fn cancel_restart(&mut self) {
		self.armed = false;
		self.close_requested = false;
		if let Some(job) = &self.job {
			job.cancel.store(true, Ordering::Relaxed);
		}
	}

	/// Called only during the application's approved shutdown, after draft/close gates.
	pub fn finish_restart(&mut self) -> Result<(), String> {
		if self.demo || !self.armed {
			return Ok(());
		}
		if self.staged.is_some() {
			std::fs::write(
				&self
					.helper
					.as_ref()
					.ok_or("No update helper is ready.")?
					.marker,
				[],
			)
			.map_err(|_| "Could not hand off the update to the installer.".to_owned())?;
			self.staged = None; // The helper owns cleanup after this handoff.
			self.helper = None;
		}
		self.armed = false;
		Ok(())
	}
}
impl Drop for Updater {
	fn drop(&mut self) {
		if let Some(job) = &self.job {
			job.cancel.store(true, Ordering::Relaxed);
		}
		let helper = self.helper.take();
		let stage = self.staged.take().or_else(|| self.cleanup_pending.take());
		if helper.is_some() || stage.is_some() {
			std::thread::spawn(move || {
				if let Some(helper) = helper {
					helper.stop();
				}
				if let Some(stage) = stage {
					install::cleanup(&stage.directory);
				}
			});
		}
	}
}

fn client() -> Result<wreq::Client, String> {
	wreq::Client::builder()
		.https_only(true)
		.no_proxy()
		.user_agent(concat!("MashCord/", env!("CARGO_PKG_VERSION")))
		.connect_timeout(Duration::from_secs(10))
		.read_timeout(Duration::from_secs(30))
		.timeout(Duration::from_secs(600))
		.redirect(wreq::redirect::Policy::custom(|attempt| {
			if attempt.previous.len() < 5
				&& url::Url::parse(&attempt.uri.to_string()).is_ok_and(|url| trusted_url(&url))
			{
				attempt.follow()
			} else {
				attempt.error("Untrusted update redirect")
			}
		}))
		.build()
		.map_err(|_| "Could not initialize secure update transport.".into())
}
fn trusted_url(url: &url::Url) -> bool {
	url.scheme() == "https"
		&& url.port_or_known_default() == Some(443)
		&& url.username().is_empty()
		&& url.password().is_none()
		&& url.fragment().is_none()
		&& matches!(
			url.host_str(),
			Some(
				"api.github.com"
					| "github.com" | "release-assets.githubusercontent.com"
					| "objects.githubusercontent.com"
					| "raw.githubusercontent.com"
			)
		)
}
async fn response(client: &wreq::Client, url: &str) -> Result<wreq::Response, String> {
	if !url::Url::parse(url).is_ok_and(|url| trusted_url(&url)) {
		return Err("The release contains an untrusted download address.".into());
	}
	let response = client
		.get(url)
		.header(wreq::header::ACCEPT, "application/vnd.github+json")
		.send()
		.await
		.map_err(|_| "Could not reach GitHub. Check your connection and try again.".to_owned())?;
	match response.status().as_u16() {
		200 => Ok(response),
		403 | 429 => Err("GitHub's update limit was reached. Try again later.".into()),
		404 => Err("No published release is available on this channel yet.".into()),
		_ => Err("GitHub could not provide the update. Try again later.".into()),
	}
}
async fn bounded_body(
	client: &wreq::Client,
	url: &str,
	limit: usize,
	cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
	let response = response(client, url).await?;
	if response
		.content_length()
		.is_some_and(|length| length > limit as u64)
	{
		return Err("Release metadata exceeds the size limit.".into());
	}
	let mut body = Vec::new();
	let mut response_body = std::pin::pin!(response.bytes_stream());
	while let Some(chunk) = futures_util::StreamExt::next(&mut response_body)
		.await
		.transpose()
		.map_err(|_| "The update response was interrupted.".to_owned())?
	{
		if cancel.load(Ordering::Relaxed) {
			return Err("Update cancelled.".into());
		}
		if chunk.len() > limit.saturating_sub(body.len()) {
			return Err("Release metadata exceeds the size limit.".into());
		}
		body.extend_from_slice(&chunk);
	}
	Ok(body)
}
fn release_version(tag: &str) -> Option<semver::Version> {
	if tag.len() > 96
		|| !tag
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
	{
		return None;
	}
	semver::Version::parse(tag.strip_prefix('v')?).ok()
}
fn asset_name(tag: &str) -> Option<String> {
	if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
		return install::appimage_session().then(|| format!("mashcord-{tag}-Linux-X64.AppImage"));
	}
	let os = if cfg!(target_os = "macos") {
		"macOS"
	} else if cfg!(windows) {
		"Windows"
	} else {
		return None;
	};
	let arch = if cfg!(target_arch = "aarch64") {
		"ARM64"
	} else if cfg!(target_arch = "x86_64") {
		"X64"
	} else {
		return None;
	};
	Some(format!("mashcord-{tag}-{os}-{arch}.zip"))
}
fn on_channel(release: &Release, version: &semver::Version, nightly: bool) -> bool {
	let is_nightly = version.pre.as_str().starts_with("nightly.");
	!release.draft && (nightly || (!release.prerelease && !is_nightly))
}
/// Releases between the running build and the newest one, notes reduced to plain bullets.
fn release_log(
	releases: &[Release],
	nightly: bool,
	current: &semver::Version,
) -> Vec<ui::updates::LogEntry> {
	let mut entries = releases
		.iter()
		.filter_map(|release| {
			let version = release_version(&release.tag_name)?;
			(version > *current && on_channel(release, &version, nightly))
				.then_some((version, release))
		})
		.collect::<Vec<_>>();
	entries.sort_by(|a, b| b.0.cmp(&a.0));
	entries
		.into_iter()
		.take(LOG_RELEASES)
		.map(|(version, release)| ui::updates::LogEntry {
			version: version.to_string(),
			date: release
				.published_at
				.as_deref()
				.and_then(|date| date.get(..10))
				.filter(|date| date.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
				.unwrap_or_default()
				.to_owned(),
			sections: release_notes(release.body.as_deref().unwrap_or_default()),
		})
		.collect()
}
/// Release-please markdown to `(heading, bullets)`: links keep their text, commit hashes go.
fn release_notes(body: &str) -> Vec<(String, Vec<String>)> {
	let body = body
		.get(..body.floor_char_boundary(LOG_NOTES))
		.unwrap_or(body);
	let mut sections: Vec<(String, Vec<String>)> = Vec::new();
	let mut items = 0;
	for line in body.lines().map(str::trim) {
		if let Some(heading) = line.strip_prefix("### ") {
			sections.push((plain_markdown(heading), Vec::new()));
		} else if let Some(item) = line.strip_prefix("* ").or_else(|| line.strip_prefix("- ")) {
			let item = plain_markdown(item);
			if item.is_empty() || items == LOG_ITEMS {
				continue;
			}
			items += 1;
			if sections.is_empty() {
				sections.push((String::new(), Vec::new()));
			}
			sections.last_mut().expect("pushed").1.push(item);
		}
	}
	sections.retain(|(_, items)| !items.is_empty());
	sections
}
fn plain_markdown(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	while let Some(open) = rest.find('[') {
		let Some(mid) = rest[open..].find("](").map(|i| open + i) else {
			break;
		};
		let Some(close) = rest[mid..].find(')').map(|i| mid + i) else {
			break;
		};
		out.push_str(&rest[..open]);
		out.push_str(&rest[open + 1..mid]);
		rest = &rest[close + 1..];
	}
	out.push_str(rest);
	let mut out = out.replace("**", "").replace('`', "");
	// Release-please closes every bullet with its commit, ` (abc1234)` once unlinked.
	if out.ends_with(')')
		&& let Some(start) = out.rfind(" (")
		&& out[start + 2..out.len() - 1]
			.bytes()
			.all(|b| b.is_ascii_hexdigit())
	{
		out.truncate(start);
	}
	out.trim().to_owned()
}
fn select_release(
	releases: Vec<Release>,
	nightly: bool,
	current: &semver::Version,
) -> Result<Option<Package>, String> {
	if releases.len() > 100 {
		return Err("The release list exceeds its limit.".into());
	}
	let mut candidates: Vec<(semver::Version, Release)> = releases
		.into_iter()
		.filter_map(|release| {
			let version = release_version(&release.tag_name)?;
			(version > *current && on_channel(&release, &version, nightly))
				.then_some((version, release))
		})
		.collect();
	candidates.sort_by(|a, b| b.0.cmp(&a.0));
	let mut first_error = None;
	for (version, release) in candidates {
		if release.assets.len() > 32 {
			first_error.get_or_insert_with(|| "The release contains too many assets.".to_owned());
			continue;
		}
		// No in-app installer for this installation: still report the newer version so the
		// UI can show it, but there is no asset to look up or download.
		let Some(wanted) = asset_name(&release.tag_name) else {
			return Ok(Some(Package {
				version: version.to_string(),
				archive: None,
				checksums: None,
				zsync: None,
			}));
		};
		let find = |name: &str| -> Result<Option<Asset>, String> {
			let mut found = release.assets.iter().filter(|asset| asset.name == name);
			let Some(asset) = found.next() else {
				return Ok(None);
			};
			if found.next().is_some()
				|| asset.size == 0
				|| asset.size > MAX_DOWNLOAD
				|| asset.browser_download_url.len() > 4096
			{
				return Err("The release asset metadata is invalid.".into());
			}
			let expected = format!(
				"https://github.com/MyMasha/MashCord/releases/download/{}/{name}",
				release.tag_name
			);
			if asset.browser_download_url != expected {
				return Err("The asset is not from the MashCord release repository.".into());
			}
			Ok(Some(asset.clone()))
		};
		let archive = match find(&wanted) {
			Ok(Some(asset)) => Some(asset),
			Ok(None) if cfg!(all(windows, target_arch = "x86_64")) => {
				match find("mashcord-windows-x64.zip") {
					Ok(asset) => asset,
					Err(err) => {
						first_error.get_or_insert(err);
						continue;
					}
				}
			}
			Ok(None) => None,
			Err(err) => {
				first_error.get_or_insert(err);
				continue;
			}
		};
		let checksums = match find("SHA256SUMS.txt") {
			Ok(asset) => asset,
			Err(err) => {
				first_error.get_or_insert(err);
				continue;
			}
		};
		// A release whose CI build is still uploading assets has no downloadable archive yet;
		// skip it rather than caching a broken URL so older installable releases still work.
		let (Some(archive), Some(checksums)) = (archive, checksums) else {
			continue;
		};
		if checksums.size > 64 * 1024 {
			first_error
				.get_or_insert_with(|| "The checksum list exceeds its size limit.".to_owned());
			continue;
		}
		let zsync = wanted
			.ends_with(".AppImage")
			.then(|| find(&format!("{wanted}.zsync")).ok().flatten())
			.flatten()
			.filter(|asset| asset.size <= delta::MAX_CONTROL as u64);
		return Ok(Some(Package {
			version: version.to_string(),
			archive: Some(archive),
			checksums: Some(checksums),
			zsync,
		}));
	}
	if let Some(err) = first_error {
		return Err(err);
	}
	Ok(None)
}
async fn check_release(
	nightly: bool,
	cancel: Arc<AtomicBool>,
) -> Result<(Option<Package>, Vec<ui::updates::LogEntry>), String> {
	let client = client()?;
	let endpoint = format!("{RELEASES}?per_page=100");
	let body = match bounded_body(&client, &endpoint, MAX_METADATA, &cancel).await {
		Ok(body) => body,
		Err(err) if err == "No published release is available on this channel yet." => {
			return Ok((None, Vec::new()));
		}
		Err(err) => return Err(err),
	};
	let releases = serde_json::from_slice::<Vec<Release>>(&body)
		.or_else(|_| serde_json::from_slice::<Release>(&body).map(|r| vec![r]))
		.map_err(|_| "GitHub returned invalid release metadata.".to_owned())?;
	let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))
		.map_err(|_| "This build has an invalid version.".to_owned())?;
	let log = release_log(&releases, nightly, &current);
	select_release(releases, nightly, &current).map(|package| (package, log))
}
fn demo_log() -> Vec<ui::updates::LogEntry> {
	[
		(
			"99.0.0",
			"2026-09-30",
			"Message search filters",
			"Fixed voice reconnects after sleep",
		),
		(
			"98.2.0",
			"2026-09-20",
			"Forum gallery view",
			"Reply previews keep their attachment icon",
		),
	]
	.into_iter()
	.map(|(version, date, feature, fix)| ui::updates::LogEntry {
		version: version.into(),
		date: date.into(),
		sections: vec![
			(
				"Features".into(),
				vec![format!("Synthetic preview: {feature}")],
			),
			(
				"Bug Fixes".into(),
				vec![format!("Synthetic preview: {fix}")],
			),
		],
	})
	.collect()
}
fn checksum(body: &[u8], name: &str) -> Result<[u8; 32], String> {
	let body = std::str::from_utf8(body).map_err(|_| "The checksum file is invalid.".to_owned())?;
	let mut result = None;
	for line in body.lines() {
		let mut fields = line.split_whitespace();
		let (Some(hash), Some(file)) = (fields.next(), fields.next()) else {
			continue;
		};
		if file
			.trim_start_matches('*')
			.strip_prefix("./")
			.unwrap_or(file.trim_start_matches('*'))
			!= name
		{
			continue;
		}
		if result.is_some()
			|| fields.next().is_some()
			|| hash.len() != 64
			|| !hash.bytes().all(|b| b.is_ascii_hexdigit())
		{
			return Err("The package checksum is invalid or duplicated.".into());
		}
		let mut bytes = [0; 32];
		for (i, byte) in bytes.iter_mut().enumerate() {
			*byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16)
				.map_err(|_| "Invalid checksum.".to_owned())?;
		}
		result = Some(bytes);
	}
	result.ok_or_else(|| "The release has no checksum for this package.".into())
}
async fn download_package(
	package: Package,
	cancel: Arc<AtomicBool>,
	progress: Arc<AtomicU64>,
) -> Result<Outcome, String> {
	// Only reachable on a platform with an in-app installer; `select_release` only omits
	// these when there is nothing to download, and that path never reaches this function.
	let archive = package
		.archive
		.ok_or("This platform cannot install updates in-app.")?;
	let checksums = package
		.checksums
		.ok_or("This platform cannot install updates in-app.")?;
	let client = client()?;
	let checksum_body =
		bounded_body(&client, &checksums.browser_download_url, 64 * 1024, &cancel).await?;
	let expected = checksum(&checksum_body, &archive.name)?;
	let mut stage = tokio::task::spawn_blocking(install::create_stage)
		.await
		.map_err(|_| "Could not prepare update storage.".to_owned())??;
	let directory = stage.directory.clone();
	let result = async {
		let reused = if let Some(control) = package.zsync.filter(|_| install::appimage_session()) {
			delta::download(
				&client,
				&archive,
				&control,
				&checksum_body,
				&stage,
				&cancel,
				&progress,
			)
			.await
			.is_ok()
		} else {
			false
		};
		if cancel.load(Ordering::Relaxed) {
			return Err("Update cancelled.".into());
		}
		if !reused {
			let partial = directory.join("package.zip");
			match tokio::fs::remove_file(&partial).await {
				Ok(()) => {}
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
				Err(_) => return Err("Could not discard the partial update.".into()),
			}
			progress.store(0, Ordering::Relaxed);
			download_full(&client, &archive, &directory, &expected, &cancel, &progress).await?;
		}
		let path = directory.clone();
		let installation = stage.installation.clone();
		let digest =
			tokio::task::spawn_blocking(move || install::unpack(&path, &installation, &cancel))
				.await
				.map_err(|_| "Could not unpack the update.".to_owned())??;
		Ok(digest)
	}
	.await;
	match result {
		Ok(digest) => {
			stage.digest = digest;
			Ok(Outcome::Downloaded(stage))
		}
		Err(error) => {
			tokio::task::spawn_blocking(move || install::cleanup(&directory))
				.await
				.ok();
			Err(error)
		}
	}
}

async fn download_full(
	client: &wreq::Client,
	archive: &Asset,
	directory: &std::path::Path,
	expected: &[u8; 32],
	cancel: &AtomicBool,
	progress: &AtomicU64,
) -> Result<(), String> {
	use tokio::io::AsyncWriteExt;
	let response = response(client, &archive.browser_download_url).await?;
	if archive.size > 0
		&& response
			.content_length()
			.is_some_and(|size| size != archive.size)
	{
		return Err("The package size does not match its release metadata.".into());
	}
	let max_size = if archive.size > 0 {
		archive.size.min(MAX_DOWNLOAD)
	} else {
		MAX_DOWNLOAD
	};
	let mut file = tokio::fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(directory.join("package.zip"))
		.await
		.map_err(|_| "Could not create the update download.".to_owned())?;
	let mut hasher = Sha256::new();
	let mut received = 0_u64;
	let mut response_body = std::pin::pin!(response.bytes_stream());
	while let Some(chunk) = futures_util::StreamExt::next(&mut response_body)
		.await
		.transpose()
		.map_err(|_| "The update download was interrupted.".to_owned())?
	{
		if cancel.load(Ordering::Relaxed) {
			return Err("Update cancelled.".into());
		}
		received = received
			.checked_add(chunk.len() as u64)
			.ok_or("Update size overflow.")?;
		if received > max_size {
			return Err("The downloaded package exceeds its size limit.".into());
		}
		file.write_all(&chunk)
			.await
			.map_err(|_| "Could not write the update. Check available disk space.".to_owned())?;
		hasher.update(&chunk);
		progress.store(received, Ordering::Relaxed);
	}
	if (archive.size > 0 && received != archive.size)
		|| received == 0
		|| hasher.finalize().as_slice() != expected.as_slice()
	{
		return Err("The update checksum or length did not match. Nothing was installed.".into());
	}
	file.sync_all()
		.await
		.map_err(|_| "Could not save the update package.".to_owned())?;
	drop(file);
	Ok(())
}

/// Offline checks used by the explicit demo debug path, never by release startup.
#[cfg(feature = "demo")]
pub fn debug_check() -> Result<(), String> {
	delta::debug_check()?;
	let stable = release_version("v1.2.3").ok_or("stable version")?;
	let nightly = release_version("v1.2.3-nightly.9.1").ok_or("nightly version")?;
	if nightly >= stable || release_version("v1.2.3/../../bad").is_some() {
		return Err("Version ordering or tag validation failed.".into());
	}
	for address in [
		"http://github.com/x",
		"https://github.com.evil.test/x",
		"https://user@github.com/x",
	] {
		if trusted_url(&url::Url::parse(address).map_err(|_| "URL parse")?) {
			return Err("Untrusted origin accepted.".into());
		}
	}
	let hash = "00".repeat(32);
	if checksum(format!("{hash}  ./package.zip\n").as_bytes(), "package.zip")? != [0; 32]
		|| checksum(
			format!("{hash}  ./package.zip\n{hash}  ./package.zip\n").as_bytes(),
			"package.zip",
		)
		.is_ok()
	{
		return Err("Checksum validation failed.".into());
	}
	let notes = release_notes(
		"## [1.0.0](https://x) (2026-09-28)\n\n### Features\n\n* **voice:** add preview by [@a](https://x) in [#457](https://x) ([f15eac0](https://x))\n",
	);
	if notes
		!= [(
			"Features".to_owned(),
			vec!["voice: add preview by @a in #457".to_owned()],
		)] {
		return Err(format!("Release notes parsed as {notes:?}."));
	}
	install::debug_check()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn release_with_assets(tag: &str, names: &[&str]) -> Release {
		Release {
			tag_name: tag.to_owned(),
			prerelease: false,
			draft: false,
			published_at: None,
			body: None,
			assets: names
				.iter()
				.map(|name| Asset {
					name: (*name).to_owned(),
					browser_download_url: format!(
						"https://github.com/MyMasha/MashCord/releases/download/{tag}/{name}"
					),
					size: 1024,
				})
				.collect(),
		}
	}

	#[test]
	fn select_release_skips_incomplete_release_without_fabricating_raw_urls() {
		let current = semver::Version::parse("0.4.5").unwrap();
		let Some(wanted) = asset_name("v0.4.6") else {
			// On builds without an in-app archive asset name, the newer version is still reported.
			let picked = select_release(vec![release_with_assets("v0.4.7", &[])], false, &current)
				.unwrap()
				.unwrap();
			assert_eq!(picked.version, "0.4.7");
			assert!(picked.archive.is_none());
			return;
		};
		let releases = vec![
			release_with_assets("v0.4.7", &[]),
			release_with_assets("v0.4.6", &[wanted.as_str(), "SHA256SUMS.txt"]),
		];
		let picked = select_release(releases, false, &current)
			.unwrap()
			.expect("complete older release should be selected");
		assert_eq!(picked.version, "0.4.6");
		let archive = picked.archive.expect("archive asset");
		assert!(
			archive
				.browser_download_url
				.contains("/releases/download/v0.4.6/")
		);
		assert!(!archive.browser_download_url.contains("/raw/"));

		// When only an incomplete newer release exists, return None rather than a dead /raw/ URL.
		let none =
			select_release(vec![release_with_assets("v0.4.7", &[])], false, &current).unwrap();
		assert!(none.is_none());
	}
}
