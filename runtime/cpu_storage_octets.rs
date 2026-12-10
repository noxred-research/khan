//! Host-native, domain-accounted immutable octet owners and range leases.
//!
//! These primitives do not enable the source CPU profile or establish source/ABI
//! qualification. Each owner and its leases pin the original allocation. Logical
//! Text/Bytes conversion changes neither the backing allocation nor root identity.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::cpu_domain::{CpuDomain, CpuError, Resources};

use super::{Charged, CoreLease, CpuPermission, CpuRootId, Rejected, RootCore};

enum Backing {
    Text(String),
    Bytes(Vec<u8>),
}

impl Backing {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes.as_slice(),
        }
    }

    fn capacity(&self) -> usize {
        match self {
            Self::Text(text) => text.capacity(),
            Self::Bytes(bytes) => bytes.capacity(),
        }
    }

    // CpuText authenticates UTF-8 once when a Bytes backing becomes Text. Since
    // backing is permanently immutable, continuation-byte checks suffice here.
    fn text_range(&self, range: &Range<usize>) -> Result<(), CpuError> {
        let bytes = self.as_slice();
        if range.start > range.end || range.end > bytes.len() {
            return Err(CpuError::Invalid("octet range"));
        }
        for boundary in [range.start, range.end] {
            if boundary != bytes.len() && bytes[boundary] & 0xc0 == 0x80 {
                return Err(CpuError::Invalid("UTF-8 boundary"));
            }
        }
        Ok(())
    }
}

fn debit_utf8(domain: &CpuDomain, len: usize) -> Result<(), CpuError> {
    let work = u64::try_from(len).map_err(|_| CpuError::Overflow("UTF-8 work"))?;
    domain.debit_work(work)
}

struct Octets {
    // Backing drops before the root metadata. Charged itself keeps its physical
    // reservation until the actual immutable allocation has been released.
    backing: Charged<Backing>,
    root: RootCore,
    utf8_valid: bool,
}

impl Octets {
    fn new(domain: &Arc<CpuDomain>, input: Backing) -> Result<Self, Rejected<Backing>> {
        let utf8_valid = matches!(&input, Backing::Text(_));
        let root = match RootCore::new(domain, input.as_slice().len()) {
            Ok(root) => root,
            Err(error) => return Err(Rejected { error, input }),
        };
        let resources = Resources {
            payload_bytes: input.capacity(),
            ..Resources::default()
        };
        let backing = Charged::new(domain, input, resources)?;
        Ok(Self {
            backing,
            root,
            utf8_valid,
        })
    }

    fn len(&self) -> usize {
        self.backing.as_slice().len()
    }

    fn prepare_conversion(&mut self, validate_utf8: bool) -> Result<(), CpuError> {
        let _access = self.root.owner_exclusive()?;
        if validate_utf8 && !self.utf8_valid {
            let bytes = self.backing.as_slice();
            debit_utf8(self.root.domain(), bytes.len())?;
            std::str::from_utf8(bytes).map_err(|_| CpuError::Invalid("UTF-8"))?;
            self.utf8_valid = true;
        }
        Ok(())
    }
}

/// Affine host-native UTF-8 owner with immutable, domain-accounted backing.
///
/// This is a native component, not a source CPU carrier or ABI certification.
/// Byte lengths exclude no data: embedded NUL bytes remain ordinary text bytes.
pub struct CpuText {
    storage: Octets,
}

#[derive(Clone)]
pub(crate) struct CpuTextPin {
    backing: Charged<Backing>,
    root: RootCore,
}

impl fmt::Debug for CpuTextPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CpuTextPin").field(&self.root.id()).finish()
    }
}

impl CpuTextPin {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.root
    }

    pub(crate) fn len(&self) -> usize {
        self.backing.as_slice().len()
    }

    pub(crate) fn lease(&self, permission: CpuPermission) -> Result<CpuTextLease, CpuError> {
        if permission != CpuPermission::Read {
            return Err(CpuError::Invalid("immutable text permission"));
        }
        let loan = self.root.lease(permission, 0..self.len())?;
        Ok(CpuTextLease {
            backing: self.backing.clone(),
            loan,
        })
    }
}

impl CpuText {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.storage.root
    }

    pub(crate) fn native_pin(&self) -> CpuTextPin {
        CpuTextPin {
            backing: self.storage.backing.clone(),
            root: self.storage.root.clone(),
        }
    }

    /// Adopt a String without copying or reducing its original spare capacity.
    ///
    /// Returns the original String unchanged if domain admission fails.
    pub fn new(domain: &Arc<CpuDomain>, input: String) -> Result<Self, Rejected<String>> {
        match Octets::new(domain, Backing::Text(input)) {
            Ok(storage) => Ok(Self { storage }),
            Err(Rejected {
                error,
                input: Backing::Text(input),
            }) => Err(Rejected { error, input }),
            Err(Rejected {
                input: Backing::Bytes(_),
                ..
            }) => unreachable!("text constructor backing"),
        }
    }

    /// Return this allocation's stable, domain-bound root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.storage.root.id()
    }

    /// Return the length in bytes, not Unicode scalar values.
    pub fn len(&self) -> usize {
        self.storage.len()
    }

    /// Return whether this text has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return the original allocation's byte capacity, including spare capacity.
    pub fn capacity(&self) -> usize {
        self.storage.backing.capacity()
    }

    /// Create an immutable absolute byte-range lease.
    ///
    /// Rejects invalid bounds, non-scalar UTF-8 boundaries, conflicting claims,
    /// cancellation, and exhausted root-loan accounting.
    pub fn lease(&self, range: Range<usize>) -> Result<CpuTextLease, CpuError> {
        self.storage.backing.text_range(&range)?;
        let loan = self.storage.root.lease(CpuPermission::Read, range)?;
        Ok(CpuTextLease {
            backing: self.storage.backing.clone(),
            loan,
        })
    }

    /// Change logical kind without copying, reallocation, or a new root.
    ///
    /// Every outstanding lease, including an empty or ancestry-retained lease,
    /// prevents conversion. Failure returns this exact owner unchanged.
    pub fn into_bytes(mut self) -> Result<CpuBytes, Rejected<Self>> {
        if let Err(error) = self.storage.prepare_conversion(false) {
            return Err(Rejected { error, input: self });
        }
        Ok(CpuBytes {
            storage: self.storage,
        })
    }
}

/// Affine host-native byte owner with immutable, domain-accounted backing.
///
/// This native component does not enable the source CPU profile.
pub struct CpuBytes {
    storage: Octets,
}

#[derive(Clone)]
pub(crate) struct CpuBytesPin {
    backing: Charged<Backing>,
    root: RootCore,
}

impl fmt::Debug for CpuBytesPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CpuBytesPin").field(&self.root.id()).finish()
    }
}

impl CpuBytesPin {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.root
    }

    pub(crate) fn len(&self) -> usize {
        self.backing.as_slice().len()
    }

    pub(crate) fn lease(&self, permission: CpuPermission) -> Result<CpuBytesLease, CpuError> {
        if permission != CpuPermission::Read {
            return Err(CpuError::Invalid("immutable bytes permission"));
        }
        let loan = self.root.lease(permission, 0..self.len())?;
        Ok(CpuBytesLease {
            backing: self.backing.clone(),
            loan,
        })
    }
}

impl CpuBytes {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.storage.root
    }

    pub(crate) fn native_pin(&self) -> CpuBytesPin {
        CpuBytesPin {
            backing: self.storage.backing.clone(),
            root: self.storage.root.clone(),
        }
    }

    /// Adopt a Vec without copying or reducing its original spare capacity.
    ///
    /// Returns the original Vec unchanged if domain admission fails.
    pub fn new(domain: &Arc<CpuDomain>, input: Vec<u8>) -> Result<Self, Rejected<Vec<u8>>> {
        match Octets::new(domain, Backing::Bytes(input)) {
            Ok(storage) => Ok(Self { storage }),
            Err(Rejected {
                error,
                input: Backing::Bytes(input),
            }) => Err(Rejected { error, input }),
            Err(Rejected {
                input: Backing::Text(_),
                ..
            }) => unreachable!("bytes constructor backing"),
        }
    }

    /// Return this allocation's stable, domain-bound root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.storage.root.id()
    }

    /// Return the byte length.
    pub fn len(&self) -> usize {
        self.storage.len()
    }

    /// Return whether this owner has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return the original allocation's byte capacity, including spare capacity.
    pub fn capacity(&self) -> usize {
        self.storage.backing.capacity()
    }

    /// Create an immutable absolute byte-range lease.
    ///
    /// Rejects invalid bounds, conflicting claims, cancellation, or loan quota.
    pub fn lease(&self, range: Range<usize>) -> Result<CpuBytesLease, CpuError> {
        let loan = self.storage.root.lease(CpuPermission::Read, range)?;
        Ok(CpuBytesLease {
            backing: self.storage.backing.clone(),
            loan,
        })
    }

    /// Validate UTF-8 and change logical kind without changing backing or root.
    ///
    /// First validation of a Vec-backed owner debits its entire byte length
    /// before scanning. Immutable backing retains that proof across roundtrips.
    /// Invalid UTF-8, live claims, or work quota returns this exact original
    /// owner, preserving bytes, allocation, and spare capacity.
    pub fn into_text(mut self) -> Result<CpuText, Rejected<Self>> {
        if let Err(error) = self.storage.prepare_conversion(true) {
            return Err(Rejected { error, input: self });
        }
        Ok(CpuText {
            storage: self.storage,
        })
    }
}

fn subrange(loan: &CoreLease, range: Range<usize>) -> Result<Range<usize>, CpuError> {
    let parent = loan.range();
    if range.start > range.end || range.end > parent.end - parent.start {
        return Err(CpuError::Invalid("octet sublease range"));
    }
    let start = parent
        .start
        .checked_add(range.start)
        .ok_or(CpuError::Overflow("octet sublease range"))?;
    let end = parent
        .start
        .checked_add(range.end)
        .ok_or(CpuError::Overflow("octet sublease range"))?;
    Ok(start..end)
}

/// Affine immutable native text claim that independently pins original backing.
///
/// A child lease survives its parent and owner. No borrowed slice depends on Arc
/// uniqueness; the original allocation is permanently immutable and pinned.
pub struct CpuTextLease {
    backing: Charged<Backing>,
    loan: CoreLease,
}

impl CpuTextLease {
    /// Return the original owner's stable root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.loan.root_id()
    }

    /// Return the absolute half-open byte range within the original root.
    pub fn range(&self) -> Range<usize> {
        self.loan.range()
    }

    /// Return the claim permission, always Read for immutable octets.
    pub fn permission(&self) -> CpuPermission {
        self.loan.permission()
    }

    /// Return the leased byte length.
    pub fn len(&self) -> usize {
        let range = self.range();
        range.end - range.start
    }

    /// Return whether this claim covers no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reborrow a range relative to this lease's start, at UTF-8 boundaries.
    ///
    /// Invalid ranges, conflicting claims, cancellation, or loan quota fail
    /// without changing this claim. Children retain authenticated ancestry.
    pub fn sublease(&self, range: Range<usize>) -> Result<Self, CpuError> {
        let range = subrange(&self.loan, range)?;
        self.backing.text_range(&range)?;
        let loan = self.loan.reborrow(CpuPermission::Read, range)?;
        Ok(Self {
            backing: self.backing.clone(),
            loan,
        })
    }

    /// Borrow UTF-8 from immutable backing after checking this live claim.
    ///
    /// UTF-8 was authenticated at owner construction or conversion. Checked
    /// scalar boundaries and immutable backing make access constant-time.
    /// The returned borrow remains valid until this lease is dropped.
    pub fn as_str(&self) -> Result<&str, CpuError> {
        let bytes = self.as_slice()?;
        // SAFETY: CpuText::new starts with a valid String; CpuBytes::into_text
        // validates the complete Vec before constructing CpuText. Only those
        // owners can create CpuTextLease, and lease/sublease reject non-scalar
        // boundaries. Backing has no mutation path and stays pinned by self.
        Ok(unsafe { std::str::from_utf8_unchecked(bytes) })
    }

    /// Borrow the leased UTF-8 bytes after checking this live claim.
    pub fn as_slice(&self) -> Result<&[u8], CpuError> {
        let range = self.range();
        let _access = self.loan.access(CpuPermission::Read, range.clone())?;
        self.backing
            .as_slice()
            .get(range)
            .ok_or(CpuError::Invalid("octet range"))
    }
}

/// Affine immutable native byte claim that independently pins original backing.
///
/// Borrow validity rests on pinned immutable allocation, never Arc uniqueness.
pub struct CpuBytesLease {
    backing: Charged<Backing>,
    loan: CoreLease,
}

impl CpuBytesLease {
    /// Return the original owner's stable root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.loan.root_id()
    }

    /// Return the absolute half-open byte range within the original root.
    pub fn range(&self) -> Range<usize> {
        self.loan.range()
    }

    /// Return the claim permission, always Read for immutable octets.
    pub fn permission(&self) -> CpuPermission {
        self.loan.permission()
    }

    /// Return the leased byte length.
    pub fn len(&self) -> usize {
        let range = self.range();
        range.end - range.start
    }

    /// Return whether this claim covers no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reborrow a byte range relative to this lease's start.
    ///
    /// Invalid ranges, conflicting claims, cancellation, or loan quota fail
    /// without changing this claim. Children retain authenticated ancestry.
    pub fn sublease(&self, range: Range<usize>) -> Result<Self, CpuError> {
        let range = subrange(&self.loan, range)?;
        let loan = self.loan.reborrow(CpuPermission::Read, range)?;
        Ok(Self {
            backing: self.backing.clone(),
            loan,
        })
    }

    /// Borrow immutable leased bytes after checking this live claim.
    ///
    /// The returned borrow remains valid until this lease is dropped, including
    /// when its original logical owner or parent lease has already been dropped.
    pub fn as_slice(&self) -> Result<&[u8], CpuError> {
        let range = self.range();
        let _access = self.loan.access(CpuPermission::Read, range.clone())?;
        self.backing
            .as_slice()
            .get(range)
            .ok_or(CpuError::Invalid("octet range"))
    }
}

impl fmt::Debug for CpuText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuText")
            .field("root_id", &self.root_id())
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .finish()
    }
}

impl fmt::Debug for CpuBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuBytes")
            .field("root_id", &self.root_id())
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .finish()
    }
}

impl fmt::Debug for CpuTextLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuTextLease")
            .field("root_id", &self.root_id())
            .field("range", &self.range())
            .finish()
    }
}

impl fmt::Debug for CpuBytesLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuBytesLease")
            .field("root_id", &self.root_id())
            .field("range", &self.range())
            .finish()
    }
}

#[cfg(test)]
#[path = "cpu_storage_octets_tests.rs"]
mod tests;
