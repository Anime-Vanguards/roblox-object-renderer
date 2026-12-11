//! The service token: what keeps other programs and user accounts on this machine from driving the render service
//! (its jobs read and write files as the account that started it). r-interface's render service checks the same kind of
//! proof, made from r-interface's own token, so r-object's client of it (render/r_interface.rs) uses [`read`] and [`proof`] too.
//!
//! The token is 32 random bytes as hex in `<state dir>/services/service.token`, made by the first service of the state
//! dir and readable by this account alone (Windows: the file's owner is this account and its only access entry is
//! this account's; elsewhere the file is 0600 in a 0700 folder). A service uses an existing file only when that still
//! holds, and replaces one that does not.
//!
//! A request carries `X-R-Object-Token: <proof>`: the hex HMAC-SHA256 of `<port>/<nonce>`, keyed with the token's text,
//! where `nonce` is the service's own (its record's `nonce`, also given in the 403 that refuses a request without a
//! good proof). A proof is good for that one service at that one port, so whatever listens at a port a stale record
//! names learns nothing it could use, and the token never leaves the state dir.

use std::{
	fs::File,
	io::{self, Read, Write},
	path::{Path, PathBuf},
};

/// The header a request's proof travels in.
pub const HEADER: &str = "X-R-Object-Token";

/// The token's file in a services folder.
pub fn path(services_dir: &Path) -> PathBuf {
	services_dir.join("service.token")
}

/// The token of `services_dir`, made when there is none (or none this account alone can read): what a service checks
/// proofs against.
pub fn ensure(services_dir: &Path) -> Result<String, String> {
	let fail = |error: io::Error| format!("the service token in {}: {error}", services_dir.display());
	std::fs::create_dir_all(services_dir).map_err(fail)?;
	os::private_dir(services_dir).map_err(fail)?;
	let file = path(services_dir);
	match read_private(&file) {
		Ok(Some(token)) => return Ok(token),
		// someone else's, readable by another account, or not a token: a new one in its place
		Ok(None) => publish(&file, true),
		Err(error) if error.kind() == io::ErrorKind::NotFound => publish(&file, false),
		Err(error) => return Err(fail(error)),
	}
	.map_err(fail)?;
	// (another start's, when it was first: a file is linked in whole, so it holds a token)
	read_private(&file)
		.map_err(fail)?
		.ok_or_else(|| format!("the service token {} cannot be kept readable by this account alone (a file system without access lists?)", file.display()))
}

/// The token of `services_dir` as a client reads it, when there is one.
pub fn read(services_dir: &Path) -> Option<String> {
	let mut text = String::new();
	File::open(path(services_dir)).ok()?.take(256).read_to_string(&mut text).ok()?;
	valid(&text)
}

/// A service's nonce: 16 random bytes as hex, made as it starts.
pub fn nonce() -> Result<String, String> {
	random_hex(16).map_err(|error| format!("random bytes for the service's nonce: {error}"))
}

/// The proof a request to the service at `port` with `nonce` carries ([`HEADER`]).
pub fn proof(token: &str, port: u16, nonce: &str) -> String {
	hex(&hmac_sha256(token.as_bytes(), format!("{port}/{nonce}").as_bytes()))
}

/// Whether a request's proof is the one expected, compared in time that does not depend on where they differ.
pub fn same(given: &str, expected: &str) -> bool {
	let (given, expected) = (given.as_bytes(), expected.as_bytes());
	if given.len() != expected.len() {
		return false;
	}
	let difference = given.iter().zip(expected).fold(0u8, |difference, (a, b)| difference | (a ^ b));
	std::hint::black_box(difference) == 0
}

/// The token in `file` when this account alone can read it and it holds one; `Ok(None)` when it is someone else's, is
/// readable by another account, or holds no token.
fn read_private(file: &Path) -> io::Result<Option<String>> {
	let mut opened = File::open(file)?;
	if !os::private_file(&opened)? {
		return Ok(None);
	}
	let mut text = String::new();
	(&mut opened).take(256).read_to_string(&mut text)?;
	Ok(valid(&text))
}

/// Writes a new token into a file of this account's alone and puts it at `file`: in place of what is there when
/// `replace`, else only where nothing is (another start's file stays, and is read).
fn publish(file: &Path, replace: bool) -> io::Result<()> {
	let temporary = file.with_extension(format!("token.{}-{}.tmp", std::process::id(), random_hex(4)?));
	let _ = std::fs::remove_file(&temporary);
	{
		let mut written = os::create_private(&temporary)?;
		written.write_all(format!("{}\n", random_hex(32)?).as_bytes())?;
		written.sync_all()?;
	}
	let placed = if replace {
		std::fs::rename(&temporary, file)
	} else {
		// a link is made only where no file is, whole: a start that finds one reads a token, never half of one
		match std::fs::hard_link(&temporary, file) {
			Err(error) if error.kind() != io::ErrorKind::AlreadyExists && !file.exists() => std::fs::rename(&temporary, file),
			Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
			_ => Ok(()),
		}
	};
	let _ = std::fs::remove_file(&temporary);
	placed
}

fn valid(text: &str) -> Option<String> {
	let token = text.trim();
	(token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| token.to_ascii_lowercase())
}

fn hex(bytes: &[u8]) -> String {
	bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random_hex(count: usize) -> io::Result<String> {
	let mut bytes = vec![0u8; count];
	os::random(&mut bytes)?;
	Ok(hex(&bytes))
}

/// HMAC-SHA256 (RFC 2104).
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
	let mut block = [0u8; 64];
	if key.len() > block.len() {
		block[..32].copy_from_slice(&sha256(key));
	} else {
		block[..key.len()].copy_from_slice(key);
	}
	let inner = sha256(&[&block.map(|byte| byte ^ 0x36)[..], message].concat());
	sha256(&[&block.map(|byte| byte ^ 0x5c)[..], &inner[..]].concat())
}

/// SHA-256 (FIPS 180-4): the proofs' HMAC, and the ports r-interface's client derives (render/r_interface.rs).
pub(crate) fn sha256(message: &[u8]) -> [u8; 32] {
	const K: [u32; 64] = [
		0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
		0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
		0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
		0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
	];
	let mut state: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
	let mut data = message.to_vec();
	data.push(0x80);
	while data.len() % 64 != 56 {
		data.push(0);
	}
	data.extend_from_slice(&((message.len() as u64) * 8).to_be_bytes());
	for block in data.chunks_exact(64) {
		let mut w = [0u32; 64];
		for (index, word) in block.chunks_exact(4).enumerate() {
			w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
		}
		for index in 16..64 {
			let s0 = w[index - 15].rotate_right(7) ^ w[index - 15].rotate_right(18) ^ (w[index - 15] >> 3);
			let s1 = w[index - 2].rotate_right(17) ^ w[index - 2].rotate_right(19) ^ (w[index - 2] >> 10);
			w[index] = w[index - 16].wrapping_add(s0).wrapping_add(w[index - 7]).wrapping_add(s1);
		}
		let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
		for index in 0..64 {
			let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
			let choose = (e & f) ^ (!e & g);
			let t1 = h.wrapping_add(s1).wrapping_add(choose).wrapping_add(K[index]).wrapping_add(w[index]);
			let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
			let majority = (a & b) ^ (a & c) ^ (b & c);
			let t2 = s0.wrapping_add(majority);
			(h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
		}
		for (value, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
			*value = value.wrapping_add(add);
		}
	}
	let mut digest = [0u8; 32];
	for (index, value) in state.iter().enumerate() {
		digest[index * 4..index * 4 + 4].copy_from_slice(&value.to_be_bytes());
	}
	digest
}

#[cfg(windows)]
mod os {
	use std::{
		ffi::c_void,
		fs::File,
		io,
		os::windows::{
			ffi::OsStrExt,
			io::{AsRawHandle, FromRawHandle},
		},
		path::Path,
	};

	type Handle = *mut c_void;

	#[repr(C)]
	struct SecurityAttributes {
		length: u32,
		descriptor: *mut c_void,
		inherit: i32,
	}

	#[repr(C)]
	struct AclSize {
		ace_count: u32,
		bytes_in_use: u32,
		bytes_free: u32,
	}

	#[link(name = "advapi32")]
	unsafe extern "system" {
		fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
		fn GetTokenInformation(token: Handle, class: u32, information: *mut c_void, length: u32, returned: *mut u32) -> i32;
		fn GetLengthSid(sid: *const c_void) -> u32;
		fn EqualSid(a: *const c_void, b: *const c_void) -> i32;
		fn ConvertSidToStringSidW(sid: *const c_void, text: *mut *mut u16) -> i32;
		fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, descriptor: *mut *mut c_void, size: *mut u32) -> i32;
		fn GetSecurityInfo(handle: Handle, kind: u32, which: u32, owner: *mut *mut c_void, group: *mut *mut c_void, dacl: *mut *mut c_void, sacl: *mut *mut c_void, descriptor: *mut *mut c_void) -> u32;
		fn GetAclInformation(acl: *const c_void, information: *mut c_void, length: u32, class: u32) -> i32;
		fn GetAce(acl: *const c_void, index: u32, ace: *mut *mut c_void) -> i32;
	}

	#[link(name = "bcrypt")]
	unsafe extern "system" {
		fn BCryptGenRandom(algorithm: Handle, buffer: *mut u8, length: u32, flags: u32) -> i32;
	}

	unsafe extern "system" {
		fn CloseHandle(handle: Handle) -> i32;
		fn LocalFree(memory: *mut c_void) -> *mut c_void;
		fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut c_void, disposition: u32, flags: u32, template: Handle) -> Handle;
	}

	const TOKEN_QUERY: u32 = 0x0008;
	const TOKEN_USER: u32 = 1;
	const SE_FILE_OBJECT: u32 = 1;
	const OWNER_SECURITY_INFORMATION: u32 = 0x1;
	const DACL_SECURITY_INFORMATION: u32 = 0x4;
	const ACL_SIZE_INFORMATION: u32 = 2;
	const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
	const ACCESS_DENIED_ACE_TYPE: u8 = 1;
	const GENERIC_READ: u32 = 0x8000_0000;
	const GENERIC_WRITE: u32 = 0x4000_0000;
	const CREATE_NEW: u32 = 1;
	const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
	const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;

	/// This account's SID (the process token's user).
	fn own_sid() -> io::Result<Vec<u8>> {
		unsafe {
			let mut token: Handle = std::ptr::null_mut();
			// (-1: the current process, what GetCurrentProcess returns)
			if OpenProcessToken(-1isize as Handle, TOKEN_QUERY, &mut token) == 0 {
				return Err(io::Error::last_os_error());
			}
			let mut needed = 0u32;
			GetTokenInformation(token, TOKEN_USER, std::ptr::null_mut(), 0, &mut needed);
			// (u64s: TOKEN_USER starts with a pointer)
			let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
			let read = GetTokenInformation(token, TOKEN_USER, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut needed);
			let error = io::Error::last_os_error();
			CloseHandle(token);
			if read == 0 {
				return Err(error);
			}
			// TOKEN_USER: SID_AND_ATTRIBUTES { PSID Sid; DWORD Attributes }
			let sid = *(buffer.as_ptr() as *const *const c_void);
			Ok(std::slice::from_raw_parts(sid as *const u8, GetLengthSid(sid) as usize).to_vec())
		}
	}

	fn wide(text: &str) -> Vec<u16> {
		text.encode_utf16().chain([0]).collect()
	}

	/// Creates `path` (not there yet) for this account alone: owned by it, and its only access entry is its own.
	pub fn create_private(path: &Path) -> io::Result<File> {
		let sid = own_sid()?;
		unsafe {
			let mut text: *mut u16 = std::ptr::null_mut();
			if ConvertSidToStringSidW(sid.as_ptr().cast(), &mut text) == 0 {
				return Err(io::Error::last_os_error());
			}
			let length = (0..).take_while(|&index| *text.add(index) != 0).count();
			let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
			LocalFree(text.cast());
			// owner: this account; DACL: protected (nothing inherited), full access for this account alone
			let sddl = wide(&format!("O:{sid_text}D:P(A;;FA;;;{sid_text})"));
			let mut descriptor: *mut c_void = std::ptr::null_mut();
			if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) == 0 {
				return Err(io::Error::last_os_error());
			}
			let attributes = SecurityAttributes { length: std::mem::size_of::<SecurityAttributes>() as u32, descriptor, inherit: 0 };
			let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
			let handle = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, (&attributes as *const SecurityAttributes).cast_mut().cast(), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
			let error = io::Error::last_os_error();
			LocalFree(descriptor);
			if handle.is_null() || handle as isize == -1 {
				return Err(error);
			}
			Ok(File::from_raw_handle(handle))
		}
	}

	/// Whether `file` is this account's alone: its owner is this account and every entry granting access grants it
	/// to this account.
	pub fn private_file(file: &File) -> io::Result<bool> {
		let sid = own_sid()?;
		unsafe {
			let (mut owner, mut dacl, mut descriptor): (*mut c_void, *mut c_void, *mut c_void) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
			let status = GetSecurityInfo(
				file.as_raw_handle(),
				SE_FILE_OBJECT,
				OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
				&mut owner,
				std::ptr::null_mut(),
				&mut dacl,
				std::ptr::null_mut(),
				&mut descriptor,
			);
			if status != 0 {
				return Err(io::Error::from_raw_os_error(status as i32));
			}
			let mine = |other: *const c_void| !other.is_null() && EqualSid(other, sid.as_ptr().cast()) != 0;
			// (no DACL at all: everyone may do anything)
			let mut private = mine(owner) && !dacl.is_null();
			if private {
				let mut size = AclSize { ace_count: 0, bytes_in_use: 0, bytes_free: 0 };
				private = GetAclInformation(dacl, (&mut size as *mut AclSize).cast(), std::mem::size_of::<AclSize>() as u32, ACL_SIZE_INFORMATION) != 0;
				for index in 0..size.ace_count {
					let mut ace: *mut c_void = std::ptr::null_mut();
					if !private || GetAce(dacl, index, &mut ace) == 0 {
						private = false;
						break;
					}
					// ACE_HEADER { BYTE AceType; BYTE AceFlags; WORD AceSize }, then the mask, then the SID
					match *(ace as *const u8) {
						ACCESS_DENIED_ACE_TYPE => {}
						ACCESS_ALLOWED_ACE_TYPE if mine((ace as *const u8).add(8).cast()) => {}
						_ => private = false,
					}
				}
			}
			LocalFree(descriptor);
			Ok(private)
		}
	}

	/// Nothing to do on Windows: the file's own access list keeps it private, whatever its folder's grants.
	pub fn private_dir(_dir: &Path) -> io::Result<()> {
		Ok(())
	}

	pub fn random(bytes: &mut [u8]) -> io::Result<()> {
		let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
		if status != 0 {
			return Err(io::Error::other(format!("BCryptGenRandom failed with status {status:#x}")));
		}
		Ok(())
	}
}

#[cfg(not(windows))]
mod os {
	use std::{
		fs::{File, OpenOptions},
		io::{self, Read},
		os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
		path::Path,
	};

	unsafe extern "C" {
		fn geteuid() -> u32;
	}

	fn me() -> u32 {
		// SAFETY: geteuid has no preconditions and cannot fail
		unsafe { geteuid() }
	}

	pub fn create_private(path: &Path) -> io::Result<File> {
		OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(path)
	}

	pub fn private_file(file: &File) -> io::Result<bool> {
		let metadata = file.metadata()?;
		Ok(metadata.uid() == me() && metadata.mode() & 0o077 == 0)
	}

	/// The folder is made this account's alone (0700) when it is this account's; one that is another's is refused.
	pub fn private_dir(dir: &Path) -> io::Result<()> {
		let metadata = std::fs::metadata(dir)?;
		if metadata.uid() != me() {
			return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} belongs to another account", dir.display())));
		}
		if metadata.mode() & 0o077 != 0 {
			std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
		}
		Ok(())
	}

	pub fn random(bytes: &mut [u8]) -> io::Result<()> {
		File::open("/dev/urandom")?.read_exact(bytes)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scratch(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("r-object-token-{name}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		dir
	}

	/// HMAC-SHA256 as RFC 4231 gives it (test cases 2 and 6: a short key, and one longer than a block).
	#[test]
	fn hmac_matches_the_standard() {
		assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
		assert_eq!(hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
	}

	/// A proof is good for one service at one port: another nonce or port makes another.
	#[test]
	fn a_proof_names_its_port_and_nonce() {
		let token = "ab".repeat(32);
		let proof = super::proof(&token, 4180, "n1");
		assert_eq!(proof.len(), 64);
		assert!(same(&proof, &super::proof(&token, 4180, "n1")));
		assert!(!same(&proof, &super::proof(&token, 4181, "n1")));
		assert!(!same(&proof, &super::proof(&token, 4180, "n2")));
		assert!(!same(&proof, &super::proof(&"cd".repeat(32), 4180, "n1")));
		assert!(!same(&proof, &proof[..63]));
		// the proof other clients make (Python's hmac, Node's createHmac) for the same token, port and nonce
		assert_eq!(super::proof(&"ab".repeat(32), 4180, "n1"), "25fb76a3ee413e5946c069eb73cf15337af5512c36e40d9714e43a325db199e7");
	}

	/// The first service makes the token, readable by this account alone; later ones and clients read the same one.
	#[test]
	fn the_token_is_made_once_and_kept_private() {
		let dir = scratch("made");
		let token = ensure(&dir).unwrap();
		assert_eq!(token.len(), 64);
		assert_eq!(ensure(&dir).unwrap(), token);
		assert_eq!(read(&dir).as_deref(), Some(token.as_str()));
		assert!(os::private_file(&File::open(path(&dir)).unwrap()).unwrap());
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			assert_eq!(std::fs::metadata(path(&dir)).unwrap().permissions().mode() & 0o777, 0o600);
			assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
		}
		assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp")), "no temporary file is left");
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A token file another account could read (here: one written as any file is, its folder's grants inherited) is
	/// replaced by one of this account's alone, as is one that holds no token.
	#[test]
	fn a_token_file_others_can_read_is_replaced() {
		let dir = scratch("open");
		std::fs::create_dir_all(&dir).unwrap();
		let planted = "0".repeat(64);
		std::fs::write(path(&dir), &planted).unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			std::fs::set_permissions(path(&dir), std::fs::Permissions::from_mode(0o644)).unwrap();
		}
		if os::private_file(&File::open(path(&dir)).unwrap()).unwrap() {
			// (a temp folder whose inherited grants are this account's alone: nothing here to replace)
			eprintln!("the temp folder grants this account alone: skipped");
			let _ = std::fs::remove_dir_all(&dir);
			return;
		}
		let token = ensure(&dir).unwrap();
		assert_ne!(token, planted);
		assert!(os::private_file(&File::open(path(&dir)).unwrap()).unwrap());
		assert_eq!(read(&dir).as_deref(), Some(token.as_str()));
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// Several starts at once agree on one token.
	#[test]
	fn starts_at_once_agree_on_one_token() {
		let dir = scratch("race");
		let tokens: Vec<String> = std::thread::scope(|scope| {
			let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| ensure(&dir).unwrap())).collect();
			handles.into_iter().map(|handle| handle.join().unwrap()).collect()
		});
		assert!(tokens.iter().all(|token| *token == tokens[0]), "{tokens:?}");
		let _ = std::fs::remove_dir_all(&dir);
	}
}
