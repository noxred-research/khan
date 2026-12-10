//! Private Linux object cache. Directory descriptors pin authority; exact keys
//! and hashes gate bytes before they can reach the executable loader.
use crate::{Diagnostic, Span};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;

const MAGIC: &[u8; 16] = b"KHANORCCACHE0001";
const HEADER_BYTES: usize = 96;
pub(super) const MAX_KEY_BYTES: usize = 5 * 1024 * 1024;
const MAX_OBJECT_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

pub(super) struct PrivateObjectCache {
    directory: File,
}

struct PublicationLock<'a>(&'a File);
impl Drop for PublicationLock<'_> {
    fn drop(&mut self) {
        let _unlocked = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn failure(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("J004", message, Span::default())
}

impl PrivateObjectCache {
    pub(super) fn open(path: &Path) -> Result<Self, Diagnostic> {
        if !path.is_absolute() || path.as_os_str().len() > 4096 {
            return Err(failure("private cache requires an absolute directory path"));
        }
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(failure(format!(
                    "cannot create private cache directory: {e}"
                )));
            }
        }
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| failure("cache directory contains NUL"))?;
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(failure("cannot open pinned private cache directory"));
        }
        let cache = Self {
            directory: unsafe { File::from_raw_fd(fd) },
        };
        cache.admit_directory()?;
        Ok(cache)
    }
    fn admit_directory(&self) -> Result<(), Diagnostic> {
        let metadata = self
            .directory
            .metadata()
            .map_err(|_| failure("cache directory metadata unavailable"))?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o7777 != 0o700
        {
            return Err(failure(
                "cache directory must be owned by this user with mode 0700",
            ));
        }
        Ok(())
    }
    fn name(key: &[u8]) -> Result<std::ffi::CString, Diagnostic> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(failure("cache key byte allowance exhausted"));
        }
        std::ffi::CString::new(format!("{}.orc", crate::digest::sha256_hex(key)))
            .map_err(|_| failure("invalid cache name"))
    }
    pub(super) fn read(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Diagnostic> {
        self.admit_directory()?;
        let name = Self::name(key)?;
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(failure("cache entry could not be safely opened"))
            };
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let before = file
            .metadata()
            .map_err(|_| failure("cache entry metadata unavailable"))?;
        if !before.is_file()
            || before.uid() != unsafe { libc::geteuid() }
            || before.mode() & 0o7777 != 0o600
            || before.nlink() != 1
        {
            return Err(failure(
                "cache entry owner, permissions or regular-file identity rejected",
            ));
        }
        if before.len() < HEADER_BYTES as u64
            || before.len() > (HEADER_BYTES + MAX_KEY_BYTES + MAX_OBJECT_BYTES) as u64
        {
            return Err(failure("cache entry length rejected"));
        }
        let mut header = [0; HEADER_BYTES];
        file.read_exact(&mut header)
            .map_err(|_| failure("cache entry header truncated"))?;
        if &header[..16] != MAGIC {
            return Err(failure("cache format/version rejected"));
        }
        let key_len = u64::from_le_bytes(header[16..24].try_into().unwrap());
        let object_len = u64::from_le_bytes(header[24..32].try_into().unwrap());
        if key_len != key.len() as u64
            || key_len > MAX_KEY_BYTES as u64
            || object_len == 0
            || object_len > MAX_OBJECT_BYTES as u64
            || HEADER_BYTES as u64 + key_len + object_len != before.len()
        {
            return Err(failure("cache declared lengths rejected"));
        }
        if header[32..64] != crate::digest::sha256_bytes(key) {
            return Err(failure("cache key hash rejected"));
        }
        let mut stored_key = vec![0; key.len()];
        file.read_exact(&mut stored_key)
            .map_err(|_| failure("cache key truncated"))?;
        if stored_key != key {
            return Err(failure("cache exact key rejected"));
        }
        let mut object = vec![0; object_len as usize];
        file.read_exact(&mut object)
            .map_err(|_| failure("cache object truncated"))?;
        if header[64..96] != crate::digest::sha256_bytes(&object) {
            return Err(failure("cache object hash rejected"));
        }
        let after = file
            .metadata()
            .map_err(|_| failure("cache final metadata unavailable"))?;
        if snapshot(&before) != snapshot(&after) {
            return Err(failure("cache entry changed during read"));
        }
        self.admit_directory()?;
        Ok(Some(object))
    }
    pub(super) fn publish(&self, key: &[u8], object: &[u8]) -> Result<(), Diagnostic> {
        self.admit_directory()?;
        let name = Self::name(key)?;
        if object.is_empty() || object.len() > MAX_OBJECT_BYTES {
            return Err(failure("cache object byte allowance exhausted"));
        }
        if unsafe { libc::flock(self.directory.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(failure("cache publication lock unavailable"));
        }
        let _lock = PublicationLock(&self.directory);
        self.admit_directory()?;
        self.reserve_publication((HEADER_BYTES + key.len() + object.len()) as u64)?;
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                c".".as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(failure("cache filesystem lacks anonymous-file publication"));
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        // The caller's umask may remove owner bits from mode 0600. This held,
        // unnamed descriptor owns the staging file; set and verify the exact
        // cache policy before any bytes or pathname become visible.
        if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } < 0 {
            return Err(failure(
                "cache staging permissions could not be established",
            ));
        }
        let staged = file
            .metadata()
            .map_err(|_| failure("cache staging metadata unavailable"))?;
        if !staged.is_file()
            || staged.uid() != unsafe { libc::geteuid() }
            || staged.mode() & 0o7777 != 0o600
            || staged.nlink() != 0
        {
            return Err(failure("cache staging ownership or permissions rejected"));
        }
        let mut header = [0; HEADER_BYTES];
        header[..16].copy_from_slice(MAGIC);
        header[16..24].copy_from_slice(&(key.len() as u64).to_le_bytes());
        header[24..32].copy_from_slice(&(object.len() as u64).to_le_bytes());
        header[32..64].copy_from_slice(&crate::digest::sha256_bytes(key));
        header[64..96].copy_from_slice(&crate::digest::sha256_bytes(object));
        file.write_all(&header)
            .and_then(|()| file.write_all(key))
            .and_then(|()| file.write_all(object))
            .and_then(|()| file.sync_all())
            .map_err(|e| failure(format!("cache staging failed: {e}")))?;
        self.admit_directory()?;
        // The held descriptor supplies the bytes; no temporary pathname can be
        // replaced. Existing entries are never overwritten or borrowed for cleanup.
        let descriptor =
            std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
        let result = unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                descriptor.as_ptr(),
                self.directory.as_raw_fd(),
                name.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        };
        if result < 0 {
            return Err(failure(format!(
                "cache publication rejected: {}",
                std::io::Error::last_os_error()
            )));
        }
        self.directory
            .sync_all()
            .map_err(|_| failure("cache publication durability uncertain"))?;
        Ok(())
    }
    fn reserve_publication(&self, bytes: u64) -> Result<(), Diagnostic> {
        let path = format!("/proc/self/fd/{}", self.directory.as_raw_fd());
        let entries =
            fs::read_dir(path).map_err(|_| failure("cache directory enumeration failed"))?;
        let mut count = 0;
        let mut total = bytes;
        for entry in entries {
            count += 1;
            if count >= MAX_ENTRIES {
                return Err(failure("cache entry count allowance exhausted"));
            }
            let entry = entry.map_err(|_| failure("cache directory entry unavailable"))?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| failure("cache contains an unrecognized entry"))?;
            if name.len() != 68
                || !name.ends_with(".orc")
                || !name[..64]
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            {
                return Err(failure("cache contains an unrecognized entry"));
            }
            let metadata = entry
                .metadata()
                .map_err(|_| failure("cache budget metadata unavailable"))?;
            total = total
                .checked_add(metadata.len())
                .filter(|total| *total <= MAX_TOTAL_BYTES)
                .ok_or_else(|| failure("cache total byte allowance exhausted"))?;
        }
        if total > MAX_TOTAL_BYTES {
            return Err(failure("cache total byte allowance exhausted"));
        }
        Ok(())
    }
}

fn snapshot(m: &fs::Metadata) -> (u64, u64, u64, u32, u32, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.uid(),
        m.mode(),
        m.nlink(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn cache() -> (std::path::PathBuf, PrivateObjectCache) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-cache-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let cache = PrivateObjectCache::open(&path).unwrap();
        (path, cache)
    }
    #[test]
    fn exact_record_roundtrip_and_atomic_new_only_publication() {
        let (path, cache) = cache();
        assert!(cache.read(b"identity").unwrap().is_none());
        cache.publish(b"identity", b"object").unwrap();
        assert_eq!(cache.read(b"identity").unwrap().unwrap(), b"object");
        assert!(cache.publish(b"identity", b"other").is_err());
        assert_eq!(cache.read(b"identity").unwrap().unwrap(), b"object");
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn stale_shared_contract_cannot_reuse_a_renamed_object_even_with_a_forged_key_digest() {
        let (path, cache) = cache();
        let old = b"shared-v1/layout-A/glue-A/runtime-A/source-A/region-A";
        let new = b"shared-v1/layout-B/glue-B/runtime-B/source-B/region-B";
        assert_eq!(old.len(), new.len());
        cache.publish(old, b"old-object").unwrap();
        assert!(cache.read(new).unwrap().is_none());
        let old_entry = path.join(PrivateObjectCache::name(old).unwrap().to_str().unwrap());
        let new_entry = path.join(PrivateObjectCache::name(new).unwrap().to_str().unwrap());
        fs::rename(old_entry, &new_entry).unwrap();
        let mut record = fs::read(&new_entry).unwrap();
        record[32..64].copy_from_slice(&crate::digest::sha256_bytes(new));
        fs::write(new_entry, record).unwrap();
        let error = cache.read(new).unwrap_err();
        assert!(error.message.contains("cache exact key rejected"));
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn permissions_hash_length_symlink_hardlink_and_fifo_fail_closed() {
        let (path, cache) = cache();
        let key = b"identity";
        cache.publish(key, b"object").unwrap();
        let entry = path.join(PrivateObjectCache::name(key).unwrap().to_str().unwrap());
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(cache.read(key).is_err());
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o600)).unwrap();
        let original = fs::read(&entry).unwrap();
        let mut bad = original.clone();
        *bad.last_mut().unwrap() ^= 1;
        fs::write(&entry, &bad).unwrap();
        assert!(cache.read(key).is_err());
        fs::write(&entry, &original[..original.len() - 1]).unwrap();
        assert!(cache.read(key).is_err());
        fs::write(&entry, &original).unwrap();
        fs::hard_link(&entry, path.join("other")).unwrap();
        assert!(cache.read(key).is_err());
        fs::remove_file(path.join("other")).unwrap();
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink("missing", &entry).unwrap();
        assert!(cache.read(key).is_err());
        fs::remove_file(&entry).unwrap();
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(entry.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(cache.read(key).is_err());
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn directory_permissions_are_rechecked_and_keys_are_bounded() {
        let (path, cache) = cache();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(cache.read(b"key").is_err());
        assert!(cache.publish(b"key", b"object").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(cache.read(b"").is_err());
        assert!(cache.publish(b"key", b"").is_err());
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn publication_lock_and_total_bytes_fail_without_visible_partial_entry() {
        let (path, cache) = cache();
        let other = File::open(&path).unwrap();
        assert_eq!(
            unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert!(cache.publish(b"key", b"object").is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_UN) }, 0);
        let name = path.join(format!("{}.orc", "0".repeat(64)));
        let sparse = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(name)
            .unwrap();
        sparse.set_len(MAX_TOTAL_BYTES).unwrap();
        assert!(cache.publish(b"key", b"object").is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn cache_entry_count_is_a_checked_publication_budget() {
        let (path, cache) = cache();
        for i in 0..MAX_ENTRIES {
            File::create(path.join(format!("{i:064x}.orc"))).unwrap();
        }
        assert!(cache.publish(b"key", b"object").is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), MAX_ENTRIES);
        fs::remove_dir_all(path).unwrap();
    }
    fn record_with(
        key: &[u8],
        object: &[u8],
    ) -> (
        std::path::PathBuf,
        PrivateObjectCache,
        std::path::PathBuf,
        Vec<u8>,
    ) {
        let (path, cache) = cache();
        cache.publish(key, object).unwrap();
        let entry = path.join(PrivateObjectCache::name(key).unwrap().to_str().unwrap());
        let record = fs::read(&entry).unwrap();
        assert_eq!(record.len(), HEADER_BYTES + key.len() + object.len());
        (path, cache, entry, record)
    }
    #[test]
    fn no_single_byte_damage_to_any_record_byte_can_return_an_object() {
        let key = b"khan-orc-object-key-v4/sweep/identity";
        let object: Vec<u8> = (0..96u8).map(|byte| byte.wrapping_mul(7) ^ 0x5a).collect();
        let (path, cache, entry, record) = record_with(key, &object);
        assert_eq!(cache.read(key).unwrap().unwrap(), object);
        for offset in 0..record.len() {
            for mask in [0x01u8, 0x80, 0xff] {
                let mut damaged = record.clone();
                damaged[offset] ^= mask;
                fs::write(&entry, &damaged).unwrap();
                assert!(
                    cache.read(key).is_err(),
                    "offset {offset} mask {mask:#x} returned an object or a miss"
                );
            }
        }
        // The sweep never altered the permitted record shape: restoring it loads again.
        fs::write(&entry, &record).unwrap();
        assert_eq!(cache.read(key).unwrap().unwrap(), object);
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn every_truncation_and_extension_of_a_record_is_rejected() {
        let key = b"khan-orc-object-key-v4/length-sweep";
        let (path, cache, entry, record) = record_with(key, b"object-bytes-0123456789");
        for length in 0..record.len() {
            fs::write(&entry, &record[..length]).unwrap();
            assert!(cache.read(key).is_err(), "truncated to {length}");
        }
        for extra in 1..=HEADER_BYTES + 8 {
            let mut longer = record.clone();
            longer.extend(std::iter::repeat_n(0xa5, extra));
            fs::write(&entry, &longer).unwrap();
            assert!(cache.read(key).is_err(), "extended by {extra}");
        }
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn swapped_or_substituted_header_digests_cannot_make_bytes_load() {
        let key = b"khan-orc-object-key-v4/foreign";
        let (path, cache, entry, record) = record_with(key, b"genuine-object");
        let mut swapped = record.clone();
        let (left, right) = swapped[32..96].split_at_mut(32);
        left.swap_with_slice(right);
        fs::write(&entry, &swapped).unwrap();
        assert!(cache.read(key).is_err());
        for (range, replacement) in [
            (32..64, &b"another-key"[..]),
            (64..96, &b"another-object"[..]),
        ] {
            let mut forged = record.clone();
            forged[range].copy_from_slice(&crate::digest::sha256_bytes(replacement));
            fs::write(&entry, &forged).unwrap();
            assert!(cache.read(key).is_err());
        }
        fs::write(&entry, &record).unwrap();
        assert_eq!(cache.read(key).unwrap().unwrap(), b"genuine-object");
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn every_single_byte_key_mutation_misses_and_never_aliases_another_entry() {
        let key = b"khan-orc-object-key-v4/mutation/identity-0123456789";
        let (path, cache, _, _) = record_with(key, b"object");
        for offset in 0..key.len() {
            for mask in [0x01u8, 0x80] {
                let mut mutated = key.to_vec();
                mutated[offset] ^= mask;
                assert!(cache.read(&mutated).unwrap().is_none(), "offset {offset}");
            }
        }
        let mut shorter = key.to_vec();
        shorter.pop();
        let mut longer = key.to_vec();
        longer.push(0);
        assert!(cache.read(&shorter).unwrap().is_none());
        assert!(cache.read(&longer).unwrap().is_none());
        assert_eq!(cache.read(key).unwrap().unwrap(), b"object");
        fs::remove_dir_all(path).unwrap();
    }
}
