//! Saved-login fallback for systems without any OS keyring. Secret files are private and
//! bounded; empty authority markers prevent older keyring entries reappearing after deletion.
use crate::CredentialError;
use client_core::auth::SessionSecret;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use zeroize::Zeroizing;

const MAX_BYTES: u64 = 8192;
const MAX_TOKEN_BYTES: u64 = 2048;
const MAX_ENTRIES: usize = 10; // Launch, eight remembered accounts and one incoming account.
const MAX_MARKERS: usize = 64; // Bounded tombstones for native stores awaiting deletion.
const MAX_FILES: usize = MAX_ENTRIES * 2 + MAX_MARKERS + 4;
const MAX_CLEANUP_SCAN: usize = 4096;
const ENC_PREFIX: &str = "MASHCORD_ENC_V1:";
const VAULT_KEY_FILE: &str = ".vault.key";
static CONFIG: Mutex<Option<PathBuf>> = Mutex::new(None);
static IO_LOCK: Mutex<()> = Mutex::new(());

pub fn configure(directory: Option<PathBuf>) {
	*CONFIG.lock().unwrap_or_else(PoisonError::into_inner) = directory;
}
pub fn configuration() -> Option<PathBuf> {
	CONFIG
		.lock()
		.unwrap_or_else(PoisonError::into_inner)
		.clone()
}
fn valid_name(name: &str) -> bool {
	name == crate::ACCOUNT
		|| name.strip_prefix(crate::ACCOUNT).is_some_and(|suffix| {
			suffix.strip_prefix('.').is_some_and(|id| {
				!id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
			})
		})
}
fn marker(name: &str) -> String {
	format!(".stale-{name}")
}
fn enc_filename(name: &str) -> String {
	format!("{name}.enc")
}
fn entries(directory: &Path) -> Result<Vec<std::fs::DirEntry>, CredentialError> {
	if !private_directory(directory, false)? {
		return Ok(Vec::new());
	}
	let mut files = Vec::new();
	for file in std::fs::read_dir(directory).map_err(|_| CredentialError::Unavailable)? {
		if files.len() == MAX_FILES {
			return Err(CredentialError::Unavailable);
		}
		files.push(file.map_err(|_| CredentialError::Unavailable)?);
	}
	Ok(files)
}
/// Interrupted temporary files never participate in restore and are removed before new IO.
pub fn cleanup_temporary(directory: &Path) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	cleanup_temporary_locked(directory)
}
fn cleanup_temporary_locked(directory: &Path) -> Result<(), CredentialError> {
	if !private_directory(directory, false)? {
		return Ok(());
	}
	let mut removed = false;
	for (scanned, file) in std::fs::read_dir(directory)
		.map_err(|_| CredentialError::Unavailable)?
		.enumerate()
	{
		if scanned >= MAX_CLEANUP_SCAN {
			break;
		}
		let file = file.map_err(|_| CredentialError::Unavailable)?;
		let name = file.file_name();
		let Some(name) = name.to_str() else {
			continue;
		};
		if name.starts_with(".pending-") || name.ends_with(".tmp") {
			match std::fs::remove_file(file.path()) {
				Ok(()) => removed = true,
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
				Err(_) => return Err(CredentialError::Unavailable),
			}
		}
	}
	if removed {
		sync_directory(directory)
	} else {
		Ok(())
	}
}
/// The committed roster bounds account authority state. Missing roster accounts
/// cannot be restored without a new owner login, so their secret and marker can go.
pub fn retain_accounts(directory: &Path, accounts: &[model::Id]) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if accounts.len() > 19 {
		return Err(CredentialError::Invalid);
	}
	cleanup_temporary_locked(directory)?;
	for file in entries(directory)? {
		let filename = file.file_name();
		let filename = filename.to_str().ok_or(CredentialError::Unavailable)?;
		let name = filename.strip_prefix(".stale-").unwrap_or(filename);
		let name = name.strip_suffix(".enc").unwrap_or(name);
		if let Some(id) = name
			.strip_prefix(crate::ACCOUNT)
			.and_then(|suffix| suffix.strip_prefix('.'))
			&& let Ok(id) = id.parse::<u64>()
			&& !accounts.contains(&model::Id(id))
		{
			match std::fs::remove_file(file.path()) {
				Ok(()) => {}
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
				Err(_) => return Err(CredentialError::Unavailable),
			}
		}
	}
	sync_directory(directory)
}
pub(crate) fn keyring_stale(directory: &Path, name: &str) -> Result<bool, CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	keyring_stale_locked(directory, name)
}
fn keyring_stale_locked(directory: &Path, name: &str) -> Result<bool, CredentialError> {
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	if !private_directory(directory, false)? {
		return Ok(false);
	}
	match std::fs::symlink_metadata(directory.join(marker(name))) {
		Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(true),
		Ok(_) => Err(CredentialError::Unavailable),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
		Err(_) => Err(CredentialError::Unavailable),
	}
}
pub(crate) fn mark_stale(directory: &Path, name: &str) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	mark_stale_locked(directory, name)
}
fn mark_stale_locked(directory: &Path, name: &str) -> Result<(), CredentialError> {
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	private_directory(directory, true)?;
	cleanup_temporary_locked(directory)?;
	let mut names = std::collections::BTreeSet::new();
	for file in entries(directory)? {
		let filename = file.file_name();
		let filename = filename.to_str().ok_or(CredentialError::Unavailable)?;
		let entry = filename.strip_prefix(".stale-").unwrap_or(filename);
		if valid_name(entry) {
			names.insert(entry.to_owned());
		}
	}
	if !names.contains(name) && names.len() >= MAX_MARKERS {
		return Err(CredentialError::Unavailable);
	}
	if !keyring_stale_locked(directory, name)? {
		atomic_write(directory, &marker(name), b"")?;
	}
	Ok(())
}
pub(crate) fn load(directory: &Path, name: &str) -> Result<Option<SessionSecret>, CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	load_file(directory, name, name)
}
#[cfg(test)]
pub(crate) fn save_encrypted_token(
	directory: &Path,
	name: &str,
	secret: &SessionSecret,
) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) || secret.expose().len() as u64 > MAX_TOKEN_BYTES {
		return Err(CredentialError::Invalid);
	}
	private_directory(directory, true)?;
	cleanup_temporary_locked(directory)?;
	let filename = enc_filename(name);
	let existing = std::fs::symlink_metadata(directory.join(&filename)).is_ok();
	let count = entries(directory)?
		.into_iter()
		.filter(|file| {
			file.file_name()
				.to_str()
				.and_then(|n| n.strip_suffix(".enc"))
				.is_some_and(valid_name)
		})
		.count();
	if !existing && count >= MAX_ENTRIES {
		return Err(CredentialError::Unavailable);
	}
	let encrypted = encrypt_payload(directory, name, secret.expose().as_bytes())?;
	atomic_write(directory, &filename, encrypted.as_bytes())
}
#[cfg(test)]
pub(crate) fn load_encrypted_token(
	directory: &Path,
	name: &str,
) -> Result<Option<SessionSecret>, CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	load_file(directory, &enc_filename(name), name)
}
pub(crate) fn forget_encrypted_token(directory: &Path, name: &str) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	if !private_directory(directory, false)? {
		return Ok(());
	}
	match std::fs::remove_file(directory.join(enc_filename(name))) {
		Ok(()) => sync_directory(directory),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(_) => Err(CredentialError::Unavailable),
	}
}
fn load_file(
	directory: &Path,
	filename: &str,
	aad_name: &str,
) -> Result<Option<SessionSecret>, CredentialError> {
	if !private_directory(directory, false)? {
		return Ok(None);
	}
	let path = directory.join(filename);
	let metadata = match std::fs::symlink_metadata(&path) {
		Ok(metadata) => metadata,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(_) => return Err(CredentialError::Unavailable),
	};
	// In particular, do not open a FIFO or follow a preexisting symlink.
	if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_BYTES {
		return Err(CredentialError::Invalid);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		if metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
			return Err(CredentialError::Unavailable);
		}
	}
	let file = std::fs::File::open(path).map_err(|_| CredentialError::Unavailable)?;
	let opened = file.metadata().map_err(|_| CredentialError::Unavailable)?;
	if !opened.is_file() || opened.len() > MAX_BYTES {
		return Err(CredentialError::Invalid);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		if opened.mode() & 0o077 != 0 || opened.nlink() != 1 {
			return Err(CredentialError::Unavailable);
		}
	}
	let mut value = Zeroizing::new(String::new());
	file.take(MAX_BYTES + 1)
		.read_to_string(&mut value)
		.map_err(|_| CredentialError::Invalid)?;
	if value.len() as u64 > MAX_BYTES {
		return Err(CredentialError::Invalid);
	}
	let trimmed = value.trim();
	let mut decoded = if let Some(rest) = trimmed.strip_prefix(ENC_PREFIX) {
		decrypt_payload(directory, aad_name, rest)?
	} else {
		if trimmed.len() as u64 > MAX_TOKEN_BYTES {
			return Err(CredentialError::Invalid);
		}
		Zeroizing::new(trimmed.to_owned())
	};
	SessionSecret::from_owner_input(std::mem::take(&mut *decoded))
		.map(Some)
		.map_err(|_| CredentialError::Invalid)
}
pub(crate) fn save(
	directory: &Path,
	name: &str,
	secret: &SessionSecret,
) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) || secret.expose().len() as u64 > MAX_TOKEN_BYTES {
		return Err(CredentialError::Invalid);
	}
	cleanup_temporary_locked(directory)?;
	let secrets = entries(directory)?
		.into_iter()
		.filter(|file| file.file_name().to_str().is_some_and(valid_name))
		.count();
	if std::fs::symlink_metadata(directory.join(name)).is_err() && secrets >= MAX_ENTRIES {
		return Err(CredentialError::Unavailable);
	}
	// Commit authority before the secret: an interrupted write must not restore an older account.
	mark_stale_locked(directory, name)?;
	let encrypted = encrypt_payload(directory, name, secret.expose().as_bytes())?;
	atomic_write(directory, name, encrypted.as_bytes())?;
	let _ = atomic_write(directory, &enc_filename(name), encrypted.as_bytes());
	Ok(())
}
fn vault_key(directory: &Path, create: bool) -> Result<Zeroizing<[u8; 32]>, CredentialError> {
	let path = directory.join(VAULT_KEY_FILE);
	match std::fs::symlink_metadata(&path) {
		Ok(metadata) => {
			if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != 64 {
				return Err(CredentialError::Invalid);
			}
			#[cfg(unix)]
			{
				use std::os::unix::fs::MetadataExt;
				if metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
					return Err(CredentialError::Unavailable);
				}
			}
			let file = std::fs::File::open(path).map_err(|_| CredentialError::Unavailable)?;
			let opened = file.metadata().map_err(|_| CredentialError::Unavailable)?;
			if !opened.is_file() || opened.len() != 64 {
				return Err(CredentialError::Invalid);
			}
			#[cfg(unix)]
			{
				use std::os::unix::fs::MetadataExt;
				if opened.mode() & 0o077 != 0 || opened.nlink() != 1 {
					return Err(CredentialError::Unavailable);
				}
			}
			let mut hex = Zeroizing::new(String::new());
			file.take(65)
				.read_to_string(&mut hex)
				.map_err(|_| CredentialError::Invalid)?;
			let bytes = Zeroizing::new(decode_hex(hex.trim())?);
			if bytes.len() != 32 {
				return Err(CredentialError::Invalid);
			}
			let mut raw = Zeroizing::new([0_u8; 32]);
			raw.copy_from_slice(&bytes);
			Ok(raw)
		}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
			let mut raw = Zeroizing::new([0_u8; 32]);
			getrandom::fill(&mut *raw).map_err(|_| CredentialError::Unavailable)?;
			let hex = Zeroizing::new(encode_hex(&*raw));
			atomic_write(directory, VAULT_KEY_FILE, hex.as_bytes())?;
			Ok(raw)
		}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(CredentialError::Invalid),
		Err(_) => Err(CredentialError::Unavailable),
	}
}
fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
	let mut state = Zeroizing::new([
		0x6170_7865,
		0x3320_646e,
		0x7962_2d32,
		0x6b20_6574,
		u32::from_le_bytes([key[0], key[1], key[2], key[3]]),
		u32::from_le_bytes([key[4], key[5], key[6], key[7]]),
		u32::from_le_bytes([key[8], key[9], key[10], key[11]]),
		u32::from_le_bytes([key[12], key[13], key[14], key[15]]),
		u32::from_le_bytes([key[16], key[17], key[18], key[19]]),
		u32::from_le_bytes([key[20], key[21], key[22], key[23]]),
		u32::from_le_bytes([key[24], key[25], key[26], key[27]]),
		u32::from_le_bytes([key[28], key[29], key[30], key[31]]),
		counter,
		u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]),
		u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]),
		u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]),
	]);
	let initial = Zeroizing::new(*state);
	fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
		s[a] = s[a].wrapping_add(s[b]);
		s[d] = (s[d] ^ s[a]).rotate_left(16);
		s[c] = s[c].wrapping_add(s[d]);
		s[b] = (s[b] ^ s[c]).rotate_left(12);
		s[a] = s[a].wrapping_add(s[b]);
		s[d] = (s[d] ^ s[a]).rotate_left(8);
		s[c] = s[c].wrapping_add(s[d]);
		s[b] = (s[b] ^ s[c]).rotate_left(7);
	}
	for _ in 0..10 {
		qr(&mut state, 0, 4, 8, 12);
		qr(&mut state, 1, 5, 9, 13);
		qr(&mut state, 2, 6, 10, 14);
		qr(&mut state, 3, 7, 11, 15);
		qr(&mut state, 0, 5, 10, 15);
		qr(&mut state, 1, 6, 11, 12);
		qr(&mut state, 2, 7, 8, 13);
		qr(&mut state, 3, 4, 9, 14);
	}
	let mut out = [0_u8; 64];
	for (i, word) in state.iter().enumerate() {
		let bytes = word.wrapping_add(initial[i]).to_le_bytes();
		out[i * 4..i * 4 + 4].copy_from_slice(&bytes);
	}
	out
}
fn chacha20_xor(key: &[u8; 32], nonce: &[u8; 12], data: &[u8]) -> Vec<u8> {
	let mut out = data.to_vec();
	for (idx, chunk) in out.chunks_mut(64).enumerate() {
		let block = Zeroizing::new(chacha20_block(key, (idx as u32).wrapping_add(1), nonce));
		for (b, k) in chunk.iter_mut().zip(block.iter()) {
			*b ^= *k;
		}
	}
	out
}
fn compute_mac(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 32] {
	let auth_block = Zeroizing::new(chacha20_block(key, 0, nonce));
	let mut mac_key = Zeroizing::new([0_u8; 32]);
	mac_key.copy_from_slice(&auth_block[..32]);
	let mut acc = [0_u8; 32];
	acc.copy_from_slice(&auth_block[32..64]);
	let mut absorb = |slice: &[u8], domain: u8| {
		let len_bytes = (slice.len() as u64).to_le_bytes();
		let mut counter = u32::from(domain) << 24;
		for (i, b) in len_bytes.iter().enumerate() {
			acc[i] ^= *b;
		}
		for chunk in slice.chunks(32) {
			for (i, b) in chunk.iter().enumerate() {
				acc[i] ^= *b;
			}
			let mut mix_nonce = [0_u8; 12];
			mix_nonce.copy_from_slice(&acc[..12]);
			let mixed = Zeroizing::new(chacha20_block(&mac_key, counter, &mix_nonce));
			counter = counter.wrapping_add(1);
			for (i, b) in acc.iter_mut().enumerate() {
				*b ^= mixed[i] ^ mixed[i + 32];
			}
		}
		let mut final_nonce = [0_u8; 12];
		final_nonce.copy_from_slice(&acc[12..24]);
		let mixed = Zeroizing::new(chacha20_block(&mac_key, counter, &final_nonce));
		for (i, b) in acc.iter_mut().enumerate() {
			*b ^= mixed[i];
		}
	};
	absorb(aad, 1);
	absorb(ciphertext, 2);
	acc
}
fn encrypt_payload(
	directory: &Path,
	name: &str,
	plaintext: &[u8],
) -> Result<Zeroizing<String>, CredentialError> {
	let key = vault_key(directory, true)?;
	let mut nonce = [0_u8; 12];
	getrandom::fill(&mut nonce).map_err(|_| CredentialError::Unavailable)?;
	let ciphertext = chacha20_xor(&key, &nonce, plaintext);
	let tag = compute_mac(&key, &nonce, name.as_bytes(), &ciphertext);
	Ok(Zeroizing::new(format!(
		"{ENC_PREFIX}{}:{}:{}",
		encode_hex(&nonce),
		encode_hex(&ciphertext),
		encode_hex(&tag)
	)))
}
fn decrypt_payload(
	directory: &Path,
	name: &str,
	payload: &str,
) -> Result<Zeroizing<String>, CredentialError> {
	let mut parts = payload.split(':');
	let (Some(nonce_hex), Some(cipher_hex), Some(tag_hex), None) =
		(parts.next(), parts.next(), parts.next(), parts.next())
	else {
		return Err(CredentialError::Invalid);
	};
	let nonce: [u8; 12] = decode_hex(nonce_hex)?
		.try_into()
		.map_err(|_| CredentialError::Invalid)?;
	let ciphertext = decode_hex(cipher_hex)?;
	if ciphertext.is_empty() || ciphertext.len() as u64 > MAX_TOKEN_BYTES {
		return Err(CredentialError::Invalid);
	}
	let tag: [u8; 32] = decode_hex(tag_hex)?
		.try_into()
		.map_err(|_| CredentialError::Invalid)?;
	let key = vault_key(directory, false)?;
	let expected = compute_mac(&key, &nonce, name.as_bytes(), &ciphertext);
	let mut diff = 0_u8;
	for (a, b) in tag.iter().zip(expected.iter()) {
		diff |= a ^ b;
	}
	if diff != 0 {
		return Err(CredentialError::Invalid);
	}
	let mut plain = Zeroizing::new(chacha20_xor(&key, &nonce, &ciphertext));
	match String::from_utf8(std::mem::take(&mut *plain)) {
		Ok(text) => Ok(Zeroizing::new(text)),
		Err(error) => {
			drop(Zeroizing::new(error.into_bytes()));
			Err(CredentialError::Invalid)
		}
	}
}
fn encode_hex(bytes: &[u8]) -> String {
	let mut out = String::with_capacity(bytes.len() * 2);
	for byte in bytes {
		use std::fmt::Write;
		let _ = write!(&mut out, "{byte:02x}");
	}
	out
}
fn decode_hex(hex: &str) -> Result<Vec<u8>, CredentialError> {
	if !hex.len().is_multiple_of(2) {
		return Err(CredentialError::Invalid);
	}
	let mut out = Vec::with_capacity(hex.len() / 2);
	for pair in hex.as_bytes().as_chunks::<2>().0 {
		let hi = (pair[0] as char)
			.to_digit(16)
			.ok_or(CredentialError::Invalid)?;
		let lo = (pair[1] as char)
			.to_digit(16)
			.ok_or(CredentialError::Invalid)?;
		out.push(((hi << 4) | lo) as u8);
	}
	Ok(out)
}
fn atomic_write(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), CredentialError> {
	let mut file = tempfile::Builder::new()
		.prefix(".pending-")
		.tempfile_in(directory)
		.map_err(|_| CredentialError::Unavailable)?;
	file.write_all(bytes)
		.and_then(|()| file.as_file().sync_all())
		.map_err(|_| CredentialError::Unavailable)?;
	file.persist(directory.join(name))
		.map_err(|_| CredentialError::Unavailable)?;
	sync_directory(directory)
}
/// Forget keeps the marker until the keyring confirms deletion, so unavailable OS stores
/// cannot later resurrect a login. The marker contains no token.
pub(crate) fn forget(directory: &Path, name: &str) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	if !private_directory(directory, false)? {
		return Ok(());
	}
	cleanup_temporary_locked(directory)?;
	let mut removed = false;
	for path in [directory.join(enc_filename(name)), directory.join(name)] {
		match std::fs::remove_file(path) {
			Ok(()) => removed = true,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(_) => return Err(CredentialError::Unavailable),
		}
	}
	if removed {
		sync_directory(directory)
	} else {
		Ok(())
	}
}
pub(crate) fn keyring_current(directory: &Path, name: &str) -> Result<(), CredentialError> {
	let _guard = IO_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
	if !valid_name(name) {
		return Err(CredentialError::Invalid);
	}
	if !private_directory(directory, false)? {
		return Ok(());
	}
	cleanup_temporary_locked(directory)?;
	let mut removed = false;
	for path in [
		directory.join(enc_filename(name)),
		directory.join(name),
		directory.join(marker(name)),
	] {
		match std::fs::remove_file(path) {
			Ok(()) => removed = true,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(_) => return Err(CredentialError::Unavailable),
		}
	}
	if removed {
		sync_directory(directory)
	} else {
		Ok(())
	}
}
fn sync_directory(directory: &Path) -> Result<(), CredentialError> {
	#[cfg(unix)]
	{
		match std::fs::File::open(directory).and_then(|file| file.sync_all()) {
			Ok(()) => Ok(()),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(_) => Err(CredentialError::Unavailable),
		}
	}
	#[cfg(not(unix))]
	{
		let _ = directory;
		Ok(())
	}
}
fn private_directory(directory: &Path, create: bool) -> Result<bool, CredentialError> {
	if create {
		#[cfg(unix)]
		{
			use std::os::unix::fs::DirBuilderExt;
			std::fs::DirBuilder::new()
				.recursive(true)
				.mode(0o700)
				.create(directory)
				.map_err(|_| CredentialError::Unavailable)?;
		}
		#[cfg(not(unix))]
		std::fs::create_dir_all(directory).map_err(|_| CredentialError::Unavailable)?;
	}
	let metadata = match std::fs::symlink_metadata(directory) {
		Ok(metadata) => metadata,
		Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
		Err(_) => return Err(CredentialError::Unavailable),
	};
	if !metadata.is_dir() || metadata.file_type().is_symlink() {
		return Err(CredentialError::Unavailable);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if metadata.permissions().mode() & 0o077 != 0 {
			return Err(CredentialError::Unavailable);
		}
	}
	Ok(true)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn round_trips_privately_and_forgets_without_restoring_stale_keyring() {
		let root = tempfile::tempdir().unwrap();
		let directory = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		assert!(load(&directory, crate::ACCOUNT).unwrap().is_none());
		for _ in 0..2 {
			save(&directory, crate::ACCOUNT, &secret).unwrap();
		}
		assert_eq!(
			load(&directory, crate::ACCOUNT).unwrap().unwrap().expose(),
			secret.expose()
		);
		assert!(keyring_stale(&directory, crate::ACCOUNT).unwrap());
		std::fs::write(
			directory.join(crate::ACCOUNT),
			vec![b'a'; MAX_BYTES as usize + 1],
		)
		.unwrap();
		assert_eq!(
			load(&directory, crate::ACCOUNT).err(),
			Some(CredentialError::Invalid)
		);
		std::fs::write(directory.join(".pending-crash"), b"SYNTHETIC").unwrap();
		forget(&directory, crate::ACCOUNT).unwrap();
		assert!(!directory.join(".pending-crash").exists());
		assert!(!directory.join(enc_filename(crate::ACCOUNT)).exists());
		assert!(load(&directory, crate::ACCOUNT).unwrap().is_none());
		assert!(
			load_encrypted_token(&directory, crate::ACCOUNT)
				.unwrap()
				.is_none()
		);
		assert!(keyring_stale(&directory, crate::ACCOUNT).unwrap());
		save(&directory, crate::ACCOUNT, &secret).unwrap();
		for id in 1..MAX_ENTRIES {
			save(&directory, &format!("{}.{id}", crate::ACCOUNT), &secret).unwrap();
		}
		assert_eq!(
			save(&directory, &format!("{}.99", crate::ACCOUNT), &secret),
			Err(CredentialError::Unavailable)
		);
		retain_accounts(&directory, &[model::Id(1)]).unwrap();
		assert!(!keyring_stale(&directory, &format!("{}.2", crate::ACCOUNT)).unwrap());
		// Orphan cleanup makes room for the incoming account before its roster is committed.
		save(&directory, &format!("{}.99", crate::ACCOUNT), &secret).unwrap();
		keyring_current(&directory, crate::ACCOUNT).unwrap();
		assert!(!keyring_stale(&directory, crate::ACCOUNT).unwrap());
	}
	#[cfg(unix)]
	#[test]
	fn rejects_insecure_paths_and_ignores_predictable_temporary_symlinks() {
		use std::os::unix::fs::{PermissionsExt, symlink};
		let root = tempfile::tempdir().unwrap();
		let directory = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		save(&directory, crate::ACCOUNT, &secret).unwrap();
		assert_eq!(
			std::fs::metadata(directory.join(crate::ACCOUNT))
				.unwrap()
				.permissions()
				.mode() & 0o077,
			0
		);
		let outside = root.path().join("outside");
		std::fs::write(&outside, b"unchanged").unwrap();
		symlink(&outside, directory.join(format!(".{}.tmp", crate::ACCOUNT))).unwrap();
		save(&directory, crate::ACCOUNT, &secret).unwrap();
		assert_eq!(std::fs::read(&outside).unwrap(), b"unchanged");
		forget(&directory, crate::ACCOUNT).unwrap();
		symlink(&outside, directory.join(crate::ACCOUNT)).unwrap();
		assert_eq!(
			load(&directory, crate::ACCOUNT).err(),
			Some(CredentialError::Invalid)
		);
		std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
		assert_eq!(
			save(&directory, crate::ACCOUNT, &secret),
			Err(CredentialError::Unavailable)
		);
	}
	#[test]
	fn marker_operations_reject_invalid_names_and_encrypted_tokens_stay_bounded() {
		let root = tempfile::tempdir().unwrap();
		let directory = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		for invalid in ["../escape", "bad/name", "", "other"] {
			assert_eq!(
				keyring_stale(&directory, invalid),
				Err(CredentialError::Invalid)
			);
			assert_eq!(
				mark_stale(&directory, invalid),
				Err(CredentialError::Invalid)
			);
		}
		save_encrypted_token(&directory, crate::ACCOUNT, &secret).unwrap();
		for id in 1..MAX_ENTRIES {
			save_encrypted_token(&directory, &format!("{}.{id}", crate::ACCOUNT), &secret).unwrap();
		}
		assert_eq!(
			save_encrypted_token(&directory, &format!("{}.99", crate::ACCOUNT), &secret),
			Err(CredentialError::Unavailable)
		);
	}
	#[test]
	fn keyring_current_removes_encrypted_token_file() {
		let root = tempfile::tempdir().unwrap();
		let dir = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		save(&dir, crate::ACCOUNT, &secret).unwrap();
		assert!(dir.join(enc_filename(crate::ACCOUNT)).exists());
		keyring_current(&dir, crate::ACCOUNT).unwrap();
		assert!(!dir.join(enc_filename(crate::ACCOUNT)).exists());
		assert!(
			load_encrypted_token(&dir, crate::ACCOUNT)
				.unwrap()
				.is_none()
		);
	}
	#[test]
	fn cleanup_temporary_and_forget_work_even_when_dir_reaches_max_files() {
		let root = tempfile::tempdir().unwrap();
		let dir = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		save(&dir, crate::ACCOUNT, &secret).unwrap();
		for index in 0..MAX_FILES {
			std::fs::write(dir.join(format!(".pending-crash-{index}")), b"SYNTHETIC").unwrap();
		}
		cleanup_temporary(&dir).unwrap();
		assert!(!dir.join(".pending-crash-0").exists());
		for index in 0..MAX_FILES {
			std::fs::write(dir.join(format!(".pending-crash-{index}")), b"SYNTHETIC").unwrap();
		}
		forget(&dir, crate::ACCOUNT).unwrap();
		assert!(!dir.join(crate::ACCOUNT).exists());
		assert!(!dir.join(enc_filename(crate::ACCOUNT)).exists());
		assert!(load(&dir, crate::ACCOUNT).unwrap().is_none());
		assert!(
			load_encrypted_token(&dir, crate::ACCOUNT)
				.unwrap()
				.is_none()
		);
	}
	#[test]
	fn mark_stale_and_retain_accounts_recover_when_dir_reaches_max_files() {
		let root = tempfile::tempdir().unwrap();
		let dir = root.path().join("login");
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SAVED_LOGIN".into()).unwrap();
		save(&dir, crate::ACCOUNT, &secret).unwrap();
		for index in 0..MAX_FILES {
			std::fs::write(dir.join(format!(".pending-crash-{index}")), b"SYNTHETIC").unwrap();
		}
		assert!(mark_stale(&dir, crate::ACCOUNT).is_ok());
		for index in 0..MAX_FILES {
			std::fs::write(dir.join(format!(".pending-crash-{index}")), b"SYNTHETIC").unwrap();
		}
		assert!(retain_accounts(&dir, &[]).is_ok());
	}
}
