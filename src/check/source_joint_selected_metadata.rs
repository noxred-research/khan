//! Actual erased control metadata, mapped through the canonical source namespace.
use super::*;
use control::ControlGraphMap as _;

struct CpuOriginalRecordedMetadataMap<'a>(CpuOriginalRecordedControlMap<'a>);
impl control::ControlGraphMap<Ty, UniversalWorker, (), SourceConditionalEnvelope>
    for CpuOriginalRecordedMetadataMap<'_>
{
    type Sort = Ty;
    type Worker = UniversalWorker;
    type Data = ();
    type Envelope = SourceConditionalEnvelope;
    fn debit(&mut self, work: usize) -> Result<(), Diagnostic> {
        self.0.debit(work)
    }
    fn push_site(&mut self, site: control::ControlMapSite) -> Result<(), Diagnostic> {
        self.0.push_site(site)
    }
    fn pop_site(&mut self) -> Result<(), Diagnostic> {
        self.0.pop_site()
    }
    fn sort(&mut self, value: &Ty) -> Result<Ty, Diagnostic> {
        self.0.sort(value)
    }
    fn worker(&mut self, value: &UniversalWorker) -> Result<UniversalWorker, Diagnostic> {
        self.0.worker(value)
    }
    fn data(&mut self, _value: &()) -> Result<(), Diagnostic> {
        self.0.debit(1)
    }
    fn envelope(
        &mut self,
        value: &SourceConditionalEnvelope,
    ) -> Result<SourceConditionalEnvelope, Diagnostic> {
        self.0.envelope(value)
    }
    fn identity(&mut self, value: ControlIdentity) -> Result<ControlIdentity, Diagnostic> {
        self.0.identity(value)
    }
    fn scope(&mut self, value: ControlScope) -> Result<ControlScope, Diagnostic> {
        self.0.scope(value)
    }
    fn channel(
        &mut self,
        value: control::ControlChannelIdentity,
    ) -> Result<control::ControlChannelIdentity, Diagnostic> {
        self.0.channel(value)
    }
    fn local_capture(
        &mut self,
        value: &control::LocalCaptureIdentity,
    ) -> Result<control::LocalCaptureIdentity, Diagnostic> {
        self.0.local_capture(value)
    }
}
impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_control_identity(
        &self,
        identity: ControlIdentity,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let identity = io.with_cursor_budget(|budget| {
            CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: self.conditional_origins(),
                budget,
                span: Span::default(),
                depth: 0,
            }
            .identity(identity)
            .map_err(source_receipt_diagnostic)
        })?;
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: self.conditional_origins(),
        }
        .identity(identity, io)
    }
    pub(in crate::check::shared_templates) fn cpu_alpha_control_scope(
        &self,
        scope: ControlScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let scope = io.with_cursor_budget(|budget| {
            CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: self.conditional_origins(),
                budget,
                span: Span::default(),
                depth: 0,
            }
            .scope(scope)
            .map_err(source_receipt_diagnostic)
        })?;
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: self.conditional_origins(),
        }
        .scope(scope, io)
    }
    pub(in crate::check::shared_templates) fn cpu_alpha_selected_control_entry(
        &self,
        entry: &control::ControlEntry<Ty, UniversalWorker, (), SourceConditionalEnvelope>,
        origins: &SourceConditionalOrigins,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let entry = io.with_cursor_budget(|budget| {
            let mut map = CpuOriginalRecordedMetadataMap(CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: origins,
                budget,
                span: Span::default(),
                depth: 0,
            });
            let entry = control::try_map_control_entry(entry, &mut map, 0)
                .map_err(source_receipt_diagnostic)?;
            if map.0.depth != 0 {
                return Err(source_receipt_error(
                    "O107",
                    "selected entry left an open mapping site",
                ));
            }
            Ok(entry)
        })?;
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: origins,
        }
        .entry(&entry, io)
    }
    pub(in crate::check::shared_templates) fn cpu_alpha_selected_control_pack(
        &self,
        pack: &control::PendingControlPack<Ty, UniversalWorker, (), SourceConditionalEnvelope>,
        origins: &SourceConditionalOrigins,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let pack = io.with_cursor_budget(|budget| {
            let mut map = CpuOriginalRecordedMetadataMap(CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: origins,
                budget,
                span: Span::default(),
                depth: 0,
            });
            let pack = control::try_map_control_pack(pack, &mut map, 0)
                .map_err(source_receipt_diagnostic)?;
            if map.0.depth != 0 {
                return Err(source_receipt_error(
                    "O107",
                    "selected pack left an open mapping site",
                ));
            }
            Ok(pack)
        })?;
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: origins,
        }
        .pack(&pack, io)
    }
    // Delegates to the ONE full stopped-job source emitter. No Debug/Ty/key blob,
    // current pointer atom or live RootReplay participates in semantic alpha.
    pub(in crate::check::shared_templates) fn cpu_alpha_known_control_exit(
        &self,
        exit: &CpuSourceKnownControlExit,
        origins: &SourceConditionalOrigins,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: origins,
        }
        .stopped_job(exit.metadata(), io)
    }
}
