//! Source-private capture of the original function return cut. It verifies a pre-handoff
//! binding; it neither transfers outputs nor certifies cleanup, a body or a final exit.
use super::*;

struct CpuSourceReturnValue {
    relation: Option<crate::ast::ResultLoan>,
}
pub(crate) struct CpuSourceReturnPacket {
    context: std::rc::Rc<CpuOriginalInputContext>,
    outputs: Vec<CpuSourceReturnValue>,
}
#[derive(Clone, Copy)]
pub(crate) struct CpuSourceReturnValueView<'a>(&'a CpuSourceReturnValue);
impl<'a> CpuSourceReturnValueView<'a> {
    pub(crate) fn relation(self) -> Option<&'a crate::ast::ResultLoan> {
        self.0.relation.as_ref()
    }
}
impl CpuSourceReturnPacket {
    pub(crate) fn context(&self) -> &std::rc::Rc<CpuOriginalInputContext> {
        &self.context
    }
    pub(crate) fn output(&self, ordinal: usize) -> Option<CpuSourceReturnValueView<'_>> {
        self.outputs.get(ordinal).map(CpuSourceReturnValueView)
    }
}
