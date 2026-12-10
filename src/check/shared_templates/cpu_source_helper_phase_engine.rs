//! Canonical helper continuation state. This module is a private child of
//! cpu_whole_helper_hooks; neither its program counters nor its work values are
//! source permits or successful-operation receipts.
use super::*;

#[path = "cpu_source_helper_phase_compound.rs"]
pub(in crate::check::shared_templates) mod compound;
#[path = "cpu_source_helper_phase_data.rs"]
pub(in crate::check::shared_templates) mod data;
#[path = "cpu_source_helper_phase_forks.rs"]
mod forks;
#[path = "cpu_source_helper_phase_observations.rs"]
mod observations;
#[path = "cpu_source_helper_phase_references.rs"]
mod references;
#[path = "cpu_source_helper_phase_surface.rs"]
pub(in crate::check::shared_templates) mod surface;
pub(crate) use references::CpuHelperPlannedReference;
