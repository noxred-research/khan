//! Genuine whole source-call argument/type capture, not activation or output authority.
use super::*;

pub(crate) struct CpuSymbolicBottomSourceCallArguments {
    caller: std::rc::Rc<CpuOriginalInputContext>,
    mark: std::rc::Rc<o::CpuSymbolicBottomNodeMark>,
    interface: std::rc::Rc<CpuOriginalJobInterface>,
}
impl CpuSymbolicBottomSourceCallArguments {
    pub(crate) fn caller(&self) -> &std::rc::Rc<CpuOriginalInputContext> {
        &self.caller
    }
    pub(crate) fn mark(&self) -> &std::rc::Rc<o::CpuSymbolicBottomNodeMark> {
        &self.mark
    }
    pub(crate) fn interface(&self) -> &std::rc::Rc<CpuOriginalJobInterface> {
        &self.interface
    }
}

// Non-Clone and source-owned. A raw Job, row, root vector or boundary cannot construct
// this capsule; only the descriptor activation producer (which requires a genuine
// CpuPortableSourceRowCandidate) may. Kernel consumes its identity at actual stack push.
pub(crate) struct CpuSymbolicDescriptorSourceCallTransport {
    arguments: std::rc::Rc<CpuSymbolicBottomSourceCallArguments>,
    scope: std::rc::Rc<o::CpuSymbolicBottomSourceCallScope>,
}
impl CpuSymbolicDescriptorSourceCallTransport {
    pub(crate) fn arguments(&self) -> &std::rc::Rc<CpuSymbolicBottomSourceCallArguments> {
        &self.arguments
    }
    pub(crate) fn scope(&self) -> &std::rc::Rc<o::CpuSymbolicBottomSourceCallScope> {
        &self.scope
    }
}
