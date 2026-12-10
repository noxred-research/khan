//! Planned declaration references are NOT native source-data references. Their
//! labels were issued by the canonical layout's real fresh-label allocator;
//! their separate nominal domain grants no Place/loan/root ownership authority.
use super::*;

#[derive(Clone)]
pub(crate) struct CpuHelperPlanIdentity(Rc<()>);
impl PartialEq for CpuHelperPlanIdentity {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for CpuHelperPlanIdentity {}
impl std::fmt::Debug for CpuHelperPlanIdentity {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("CpuHelperPlanIdentity")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CpuHelperPlannedReference {
    plan: CpuHelperPlanIdentity,
    // A RESERVED source plan label, not a storage snapshot or native owner.
    label: Place,
}
impl o::CpuWholeCallAlpha for CpuHelperPlannedReference {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.symbol("source-helper-planned-data", self)
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
}
impl CpuHelperPlannedReference {
    pub(crate) fn cpu_alpha_borrowed(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.charge(1, 0, 0)?;
        let mut shell = self.clone();
        o::CpuWholeCallAlpha::cpu_alpha(&mut shell, io)
    }
    pub(crate) fn cpu_alpha_declared_payload_birth(
        &self,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("DeclaredHelperPayloadBirth", |io| {
            self.cpu_alpha_borrowed(io)
        })
    }
}
