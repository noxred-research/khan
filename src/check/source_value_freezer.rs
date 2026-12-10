//! Canonical whole Value/leaf freezing with typed key resolution.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::check::shared_templates) enum CpuSourceValueKey {
    Data(Place),
    Loan(LoanId),
    Scalar(u64),
    // Birth is contextual: planned layout birth0 for a fresh root must not
    // collide with a real existing header's birth0 or another planned root.
    PayloadStorage { root: Place, birth: u64 },
}

pub(super) fn freeze_source_value_with_logical(
    value: Value,
    keys: &mut control::ControlSummaryFreezer,
    bindings: &mut Vec<o::CpuProducerInstance>,
    loans: &mut Vec<o::CpuLogicalLoanKey>,
    regions: &mut BTreeMap<Region, usize>,
    bottom: &mut SourceBottomKeys,
) -> Result<FrozenSourceData, Diagnostic> {
    freeze_source_value_with_logical_keys(
        value,
        keys,
        bindings,
        loans,
        regions,
        bottom,
        &mut |key, keys| {
            Ok(match key {
                CpuSourceValueKey::Data(place) => keys.data(u64::from(place.0)),
                CpuSourceValueKey::Loan(loan) => keys.loan(u64::from(loan.0)),
                CpuSourceValueKey::Scalar(scalar) => keys.scalar(scalar),
                CpuSourceValueKey::PayloadStorage { birth, .. } => keys.storage(birth),
            })
        },
    )
}

fn freeze_source_value_with_logical_keys<R>(
    value: Value,
    keys: &mut control::ControlSummaryFreezer,
    bindings: &mut Vec<o::CpuProducerInstance>,
    loans: &mut Vec<o::CpuLogicalLoanKey>,
    regions: &mut BTreeMap<Region, usize>,
    bottom: &mut SourceBottomKeys,
    resolve: &mut R,
) -> Result<FrozenSourceData, Diagnostic>
where
    R: FnMut(CpuSourceValueKey, &mut control::ControlSummaryFreezer) -> Result<usize, Diagnostic>,
{
    fn inherited_root(value: &Value, root: Term) -> Option<&o::CpuInheritedOrigin> {
        if value.root == root
            && let Some(logical) = &value.aggregate_root
            && let o::CpuSymbolicProducerInput::Entry {
                coordinate: o::CpuSymbolicEntryCoordinate::Inherited(origin),
                ..
            } = logical.input()
        {
            return Some(origin);
        }
        match &value.data {
            Data::Leaf(leaf) if value.root == root => leaf.inherited_origin.as_ref(),
            Data::Record(fields) => fields.iter().find_map(|field| inherited_root(field, root)),
            _ => None,
        }
    }
    let root = match value.root {
        Term::Known(Lifetime::CpuCapture(_)) => FrozenSourceRoot::Inherited(
            inherited_root(&value, value.root).cloned().ok_or_else(|| {
                error(
                    "frozen CPU data root lacks its exact inherited envelope coordinate",
                    Span::default(),
                )
            })?,
        ),
        Term::Known(lifetime) => FrozenSourceRoot::Known(lifetime),
        Term::Pending => FrozenSourceRoot::Pending,
    };
    // Logical/loan/lifetime/bottom registries remain the existing authentic
    // canonical registries. The resolver does NOT create replacement roots.
    let logical = value
        .aggregate_root
        .as_ref()
        .map(|root| freeze_source_logical_root(root, bindings, loans, regions))
        .transpose()?;
    let bottom_metadata = source_bottom_metadata(bottom, value.bottom_metadata.as_ref())?;
    let bottom_aggregate_root = source_bottom_root(bottom, value.bottom_aggregate_root)?;
    let data = match value.data {
        Data::Copy => FrozenSourceDataKind::Copy,
        Data::Leaf(leaf) => freeze_source_leaf_with_resolver(leaf, keys, resolve)?,
        Data::Record(fields) => FrozenSourceDataKind::Record(
            fields
                .into_iter()
                .map(|field| {
                    freeze_source_value_with_logical_keys(
                        field, keys, bindings, loans, regions, bottom, resolve,
                    )
                })
                .collect::<Result<_, _>>()?,
        ),
        Data::Control(value) => FrozenSourceDataKind::Control(ControlValue {
            identity: value.identity.map(|identity| keys.identity(identity)),
            alternative: value.alternative,
            pending: value.pending.map(|identity| keys.identity(identity)),
        }),
    };
    Ok(FrozenSourceData {
        ty: value.ty,
        original_type: value.original_type,
        data,
        logical,
        bottom_metadata,
        bottom_aggregate_root,
        named: value.named,
        scalar: value
            .scalar
            .map(|scalar| resolve(CpuSourceValueKey::Scalar(scalar), keys))
            .transpose()?,
        root,
        selection: value.selection,
    })
}

fn freeze_source_payload_key_with_resolver<R>(
    key: PayloadKey,
    keys: &mut control::ControlSummaryFreezer,
    resolve: &mut R,
) -> Result<(usize, usize, Vec<LoanPathStep>), Diagnostic>
where
    R: FnMut(CpuSourceValueKey, &mut control::ControlSummaryFreezer) -> Result<usize, Diagnostic>,
{
    let root = resolve(CpuSourceValueKey::Data(key.root), keys)?;
    let birth = resolve(
        CpuSourceValueKey::PayloadStorage {
            root: key.root,
            birth: key.birth,
        },
        keys,
    )?;
    Ok((root, birth, key.path))
}

/// The SAME canonical leaf branch, also used for the real ordered physical
/// leaf worklists. No dummy Value, logical root, type or owner is constructed.
pub(in crate::check::shared_templates) fn freeze_source_leaf_with_resolver<R>(
    leaf: Leaf,
    keys: &mut control::ControlSummaryFreezer,
    resolve: &mut R,
) -> Result<FrozenSourceDataKind, Diagnostic>
where
    R: FnMut(CpuSourceValueKey, &mut control::ControlSummaryFreezer) -> Result<usize, Diagnostic>,
{
    let place = resolve(CpuSourceValueKey::Data(leaf.place), keys)?;
    let loan = leaf
        .loan
        .map(|loan| resolve(CpuSourceValueKey::Loan(loan), keys))
        .transpose()?;
    let origin = leaf
        .origin
        .map(|origin| {
            let root = resolve(CpuSourceValueKey::Data(origin.root), keys)?;
            Ok::<_, Diagnostic>((origin.input, root, origin.path, origin.permission))
        })
        .transpose()?;
    let pin = leaf
        .pin
        .map(|key| freeze_source_payload_key_with_resolver(key, keys, resolve))
        .transpose()?;
    let payload_chain = leaf
        .payload_chain
        .into_iter()
        .map(|link| {
            Ok::<_, Diagnostic>((
                link.path,
                freeze_source_payload_key_with_resolver(link.key, keys, resolve)?,
            ))
        })
        .collect::<Result<_, _>>()?;
    Ok(FrozenSourceDataKind::Leaf {
        place,
        loan,
        origin,
        inherited_origin: leaf.inherited_origin,
        slot: leaf.slot,
        copy: leaf.copy,
        pin,
        payload_chain,
        grounded: leaf.grounded,
    })
}
