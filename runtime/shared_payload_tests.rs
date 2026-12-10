use super::*;
use crate::test_allocator::{NoAlloc, fail_after};
use std::cell::RefCell;
use std::sync::{Arc, Barrier};
use std::thread;

thread_local! {
    static TEARDOWN: RefCell<([usize; 32], usize)> = const { RefCell::new(([0; 32], 0)) };
}

pub(super) fn record_teardown(label: usize) {
    TEARDOWN.with(|trace| {
        let mut trace = trace.borrow_mut();
        let index = trace.1;
        trace.0[index] = label;
        trace.1 += 1;
    });
}

fn label<M: Mode>(mut value: Payload<M>, label: usize) -> Payload<M> {
    match value.storage.as_mut().unwrap() {
        Representation::Inline(storage) => storage.completion_label = Some(label),
        Representation::Tree(storage) => storage.completion_label = Some(label),
    }
    value
}
fn limits() -> Limits {
    Limits::default()
}
fn local_i64(value: i64) -> LocalPayload {
    LocalPayload::scalar(ScalarValue::I64(value), limits()).unwrap()
}
fn transfer_i64(value: i64) -> TransferPayload {
    TransferPayload::scalar(ScalarValue::I64(value), limits()).unwrap()
}
fn record_type<M: Mode>(fields: &[Payload<M>]) -> PayloadType {
    let types: Vec<_> = fields.iter().map(|field| field.ty().clone()).collect();
    PayloadType::record(&types, limits()).unwrap()
}
fn local_edge(edge: ConfinedEdge) -> LocalPayload {
    let (family, strength, payload) = <Confined as private::Engine>::edge_type(&edge);
    let ty = PayloadType::shared(family, strength, payload, limits()).unwrap();
    LocalPayload::edge(ty, edge, limits()).unwrap()
}
fn transfer_edge(edge: TransferEdge) -> TransferPayload {
    let (family, strength, payload) = <Transferable as private::Engine>::edge_type(&edge);
    let ty = PayloadType::shared(family, strength, payload, limits()).unwrap();
    TransferPayload::edge(ty, edge, limits()).unwrap()
}

#[test]
fn intrinsic_scalars_text_and_bytes_preserve_actual_values_and_storage() {
    let values = [
        ScalarValue::Unit,
        ScalarValue::Bool(true),
        ScalarValue::I32(i32::MIN),
        ScalarValue::I64(i64::MAX),
        ScalarValue::F32(-0.0),
        ScalarValue::F64(1.25),
    ];
    for value in values {
        let local = LocalPayload::scalar(value, limits()).unwrap();
        assert_eq!(local.ty(), &PayloadType::scalar(value.kind()));
        assert_eq!(local.view().scalar(), Some(value));
        let transfer = TransferPayload::scalar(value, limits()).unwrap();
        assert_eq!(transfer.view().scalar(), Some(value));
        assert!(transfer.ty().is_transferable());
    }
    let text = String::from("Khan \0 λ 🦀");
    let text_pointer = text.as_ptr();
    let text = LocalPayload::text(text, limits()).unwrap();
    assert_eq!(text.ty(), &PayloadType::text());
    assert_eq!(text.view().text(), Some("Khan \0 λ 🦀"));
    assert_eq!(text.view().text().unwrap().as_ptr(), text_pointer);
    let bytes = vec![0, 255, 128, 7];
    let pointer = bytes.as_ptr();
    let bytes = TransferPayload::bytes(bytes, limits()).unwrap();
    assert_eq!(bytes.ty(), &PayloadType::bytes());
    assert_eq!(bytes.view().bytes(), Some(&[0, 255, 128, 7][..]));
    assert_eq!(bytes.view().bytes().unwrap().as_ptr(), pointer);
    let Leaf::Bytes(bytes) = bytes.into_leaf(limits()).unwrap() else {
        panic!("wrong leaf")
    };
    assert_eq!(bytes.as_ptr(), pointer);
    let Leaf::Text(text) = text.into_leaf(limits()).unwrap() else {
        panic!("wrong leaf")
    };
    assert_eq!(text.as_ptr(), text_pointer);
    assert_eq!(text, "Khan \0 λ 🦀");
}

#[test]
fn buffer_capacity_limits_and_rejected_extraction_preserve_original_allocation() {
    let mut values = Vec::with_capacity(17);
    values.extend_from_slice(&[i64::MIN, 0, i64::MAX]);
    let pointer = values.as_ptr();
    let capacity = values.capacity();
    let bytes = capacity * size_of::<i64>() + size_of::<Storage<Transferable>>();
    let exact = Limits {
        max_nodes: 1,
        max_bytes: bytes,
        max_type_nodes: 1,
    };
    let rejected = TransferPayload::buffer_i64(
        values,
        Limits {
            max_bytes: bytes - 1,
            ..exact
        },
    )
    .unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.as_ptr(), pointer);
    assert_eq!(rejected.input.capacity(), capacity);
    let rejected = TransferPayload::buffer_i64(
        rejected.input,
        Limits {
            max_nodes: 0,
            ..exact
        },
    )
    .unwrap_err();
    assert_eq!(rejected.error, Error::NodeLimit);
    let rejected = TransferPayload::buffer_i64(
        rejected.input,
        Limits {
            max_type_nodes: 0,
            ..exact
        },
    )
    .unwrap_err();
    assert_eq!(rejected.error, Error::TypeLimit);
    fail_after(Some(0));
    let value = {
        let _guard = NoAlloc::new();
        TransferPayload::buffer_i64(rejected.input, exact).unwrap()
    };
    fail_after(None);
    assert_eq!(value.ty(), &PayloadType::buffer_i64());
    assert_eq!(value.ty().kind(), PayloadKind::BufferI64);
    assert_eq!(value.reserved_bytes(), bytes);
    assert_eq!(
        value.view().buffer_i64(),
        Some(&[i64::MIN, 0, i64::MAX][..])
    );
    assert_eq!(value.view().buffer_i64().unwrap().as_ptr(), pointer);
    assert!(value.view().scalar().is_none());
    assert!(value.view().bytes().is_none());
    let rejected = value
        .into_leaf(Limits {
            max_bytes: bytes - 1,
            ..exact
        })
        .unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(
        rejected.input.view().buffer_i64().unwrap().as_ptr(),
        pointer
    );
    fail_after(Some(0));
    let leaf = {
        let _guard = NoAlloc::new();
        rejected.input.into_leaf(exact).unwrap()
    };
    fail_after(None);
    let Leaf::Buffer(values) = leaf else {
        panic!("wrong buffer leaf")
    };
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values.capacity(), capacity);
    assert_eq!(values, [i64::MIN, 0, i64::MAX]);
}

#[test]
fn reserved_buffer_shells_admit_capacity_before_moving_and_support_empty_buffers() {
    let mut values = Vec::with_capacity(11);
    values.extend_from_slice(&[-9, 23]);
    let pointer = values.as_ptr();
    let owned_bytes = values.capacity() * size_of::<i64>();
    let bytes = owned_bytes + size_of::<Storage<Confined>>();
    let exact = Limits {
        max_bytes: bytes,
        ..limits()
    };
    assert_eq!(
        LocalPayload::reserve_leaf(
            PayloadType::buffer_i64(),
            owned_bytes,
            Limits {
                max_bytes: bytes - 1,
                ..exact
            },
        )
        .unwrap_err(),
        Error::ByteLimit
    );
    let mut shell =
        LocalPayload::reserve_leaf(PayloadType::buffer_i64(), owned_bytes, exact).unwrap();
    fail_after(Some(0));
    let leaf = {
        let _guard = NoAlloc::new();
        shell.fill_reserved_leaf(Leaf::Buffer(values));
        assert_eq!(shell.view().buffer_i64().unwrap().as_ptr(), pointer);
        shell.into_leaf(exact).unwrap()
    };
    fail_after(None);
    let Leaf::Buffer(values) = leaf else {
        panic!("wrong buffer leaf")
    };
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values, [-9, 23]);
    let empty = LocalPayload::buffer_i64(Vec::new(), limits()).unwrap();
    assert_eq!(empty.view().buffer_i64(), Some(&[][..]));
    let Leaf::Buffer(empty) = empty.into_leaf(limits()).unwrap() else {
        panic!("wrong empty buffer leaf")
    };
    assert_eq!(empty.capacity(), 0);
    assert_eq!(
        LocalPayload::reserve_leaf(PayloadType::buffer_i64(), usize::MAX, limits()).unwrap_err(),
        Error::Overflow
    );
}

#[test]
fn nested_record_and_active_variant_keep_buffer_storage_and_exact_types() {
    let values = vec![31, -47, 59];
    let pointer = values.as_ptr();
    let buffer = LocalPayload::buffer_i64(values, limits()).unwrap();
    let wrong = PayloadType::record(&[PayloadType::bytes()], limits()).unwrap();
    let rejected = LocalPayload::record(wrong, vec![buffer], limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    assert_eq!(
        rejected.input[0].view().buffer_i64().unwrap().as_ptr(),
        pointer
    );
    let record_type = PayloadType::record(&[PayloadType::buffer_i64()], limits()).unwrap();
    let record = LocalPayload::record(record_type.clone(), rejected.input, limits()).unwrap();
    let variant_type =
        PayloadType::variant(&[vec![PayloadType::bytes()], vec![record_type]], limits()).unwrap();
    let value = LocalPayload::variant(variant_type, 1, vec![record], limits()).unwrap();
    assert_eq!(value.view().variant_tag(), Some(1));
    assert_eq!(
        value
            .view()
            .field(0)
            .unwrap()
            .field(0)
            .unwrap()
            .buffer_i64(),
        Some(&[31, -47, 59][..])
    );
    let mut fields = value.into_fields(limits()).unwrap();
    let mut fields = fields.pop().unwrap().into_fields(limits()).unwrap();
    let Leaf::Buffer(values) = fields.pop().unwrap().into_leaf(limits()).unwrap() else {
        panic!("wrong nested buffer leaf")
    };
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values, [31, -47, 59]);
}

#[test]
fn buffer_schema_graphs_keep_builtin_identity_and_derive_edge_transferability() {
    let schema = PayloadSchema::new(
        vec![
            SchemaDefinition::BufferI64,
            SchemaDefinition::Bytes,
            SchemaDefinition::Scalar(ScalarKind::I64),
            SchemaDefinition::Record(vec![0]),
            SchemaDefinition::Shared {
                family: Family::Atomic,
                strength: Strength::Weak,
                payload: 0,
            },
            SchemaDefinition::Shared {
                family: Family::Local,
                strength: Strength::Weak,
                payload: 0,
            },
            SchemaDefinition::Variant(vec![vec![3, 4], vec![5]]),
        ],
        SchemaLimits::default(),
    )
    .unwrap();
    let buffer = schema.get(0).unwrap();
    assert_eq!(buffer, PayloadType::buffer_i64().as_ref());
    assert_ne!(buffer, schema.get(1).unwrap());
    assert_ne!(buffer, schema.get(2).unwrap());
    assert_eq!(buffer.to_owned(), PayloadType::buffer_i64());
    assert!(buffer.is_transferable());
    assert_eq!(buffer.logical_nodes(), 1);
    assert_eq!(
        schema.get(3).unwrap().field_types(None).unwrap().get(0),
        Some(buffer)
    );
    assert!(schema.get(3).unwrap().is_transferable());
    assert!(schema.get(4).unwrap().is_transferable());
    assert!(!schema.get(5).unwrap().is_transferable());
    let variant = schema.get(6).unwrap().to_owned();
    assert!(!variant.is_transferable());
    let rejected = TransferPayload::variant(variant.clone(), 0, vec![], limits()).unwrap_err();
    assert_eq!(rejected.error, Error::NotTransferable);
    let buffer = LocalPayload::buffer_i64(vec![71], limits()).unwrap();
    let record =
        LocalPayload::record(schema.get(3).unwrap().to_owned(), vec![buffer], limits()).unwrap();
    let weak = AtomicWeak::empty(PayloadType::buffer_i64()).unwrap();
    let edge = LocalPayload::edge(
        schema.get(4).unwrap().to_owned(),
        ConfinedEdge::TransferWeak(weak),
        limits(),
    )
    .unwrap();
    let value = LocalPayload::variant(variant, 0, vec![record, edge], limits()).unwrap();
    assert_eq!(
        value
            .view()
            .field(0)
            .unwrap()
            .field(0)
            .unwrap()
            .buffer_i64(),
        Some(&[71][..])
    );
}

#[test]
fn buffer_atomic_edges_cross_threads_and_extract_the_original_allocation() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TransferPayload>();
    assert_send_sync::<AtomicStrong>();
    let mut values = Vec::with_capacity(13);
    values.extend_from_slice(&[101, -103]);
    let pointer = values.as_ptr() as usize;
    let capacity = values.capacity();
    let owner = AtomicStrong::new(
        TransferPayload::buffer_i64(values, limits()).unwrap(),
        limits(),
    )
    .unwrap();
    let observer = owner.downgrade();
    let fields = vec![
        transfer_edge(TransferEdge::Weak(owner.downgrade())),
        transfer_edge(TransferEdge::Strong(owner)),
    ];
    let value = TransferPayload::record(record_type(&fields), fields, limits()).unwrap();
    let values = thread::spawn(move || {
        let mut fields = value.into_fields(limits()).unwrap();
        let Leaf::Edge(TransferEdge::Strong(owner)) =
            fields.pop().unwrap().into_leaf(limits()).unwrap()
        else {
            panic!("wrong strong edge")
        };
        let Leaf::Edge(TransferEdge::Weak(weak)) =
            fields.pop().unwrap().into_leaf(limits()).unwrap()
        else {
            panic!("wrong weak edge")
        };
        let duplicate = weak.upgrade().unwrap();
        assert_eq!(
            duplicate.payload().view().buffer_i64(),
            Some(&[101, -103][..])
        );
        let rejected = owner.try_unwrap(limits()).unwrap_err();
        assert_eq!(rejected.error, Error::NotUnique);
        drop(duplicate);
        let value = rejected.input.try_unwrap(limits()).unwrap();
        assert!(weak.upgrade().is_none());
        let Leaf::Buffer(values) = value.into_leaf(limits()).unwrap() else {
            panic!("wrong buffer leaf")
        };
        values
    })
    .join()
    .unwrap();
    assert!(observer.upgrade().is_none());
    assert_eq!(values.as_ptr() as usize, pointer);
    assert_eq!(values.capacity(), capacity);
    assert_eq!(values, [101, -103]);
}

#[test]
fn failed_buffer_publication_preserves_storage_and_local_edge_teardown_never_allocates() {
    let mut values = Vec::with_capacity(7);
    values.extend_from_slice(&[107, -109]);
    let pointer = values.as_ptr();
    let buffer = LocalPayload::buffer_i64(values, limits()).unwrap();
    fail_after(Some(0));
    let result = LocalStrong::new(buffer, limits());
    fail_after(None);
    let rejected = result.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert_eq!(
        rejected.input.view().buffer_i64().unwrap().as_ptr(),
        pointer
    );
    let owner = LocalStrong::new(rejected.input, limits()).unwrap();
    let observer = owner.downgrade();
    let upgraded = observer.upgrade().unwrap();
    assert_eq!(
        upgraded.payload().view().buffer_i64().unwrap().as_ptr(),
        pointer
    );
    drop(upgraded);
    let edge = local_edge(ConfinedEdge::LocalStrong(owner));
    let variant_type = PayloadType::variant(&[vec![edge.ty().clone()], vec![]], limits()).unwrap();
    let value = LocalPayload::variant(variant_type, 0, vec![edge], limits()).unwrap();
    let record = LocalPayload::record(
        record_type(std::slice::from_ref(&value)),
        vec![value],
        limits(),
    )
    .unwrap();
    fail_after(Some(0));
    {
        let _guard = NoAlloc::new();
        drop(record);
    }
    fail_after(None);
    assert!(observer.upgrade().is_none());
    let atomic_local = AtomicLocalStrong::new(
        LocalPayload::buffer_i64(vec![113], limits()).unwrap(),
        limits(),
    )
    .unwrap();
    let weak = atomic_local.downgrade();
    let value = atomic_local.try_unwrap(limits()).unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(value.view().buffer_i64(), Some(&[113][..]));
}

#[test]
fn generative_aggregate_identity_is_exact_and_moves_do_not_copy_children() {
    let nested = LocalPayload::record(
        PayloadType::record(&[PayloadType::scalar(ScalarKind::I64)], limits()).unwrap(),
        vec![local_i64(37)],
        limits(),
    )
    .unwrap();
    let nested_pointer = nested.storage().data_fields_pointer();
    let nested_schema = nested.ty().clone();
    let different_identity =
        PayloadType::record(&[PayloadType::scalar(ScalarKind::I64)], limits()).unwrap();
    assert_ne!(nested_schema, different_identity);
    let incorrect = PayloadType::record(&[different_identity], limits()).unwrap();
    let rejected = LocalPayload::record(incorrect, vec![nested], limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    assert_eq!(
        rejected.input[0].storage().data_fields_pointer(),
        nested_pointer
    );
    let correct = PayloadType::record(&[nested_schema], limits()).unwrap();
    let record = LocalPayload::record(correct, rejected.input, limits()).unwrap();
    assert_eq!(
        record.view().field(0).unwrap().field(0).unwrap().scalar(),
        Some(ScalarValue::I64(37))
    );
    assert!(record.view().field(1).is_none());
    let children = record.into_fields(limits()).unwrap();
    assert_eq!(children[0].storage().data_fields_pointer(), nested_pointer);
    assert_eq!(children[0].view().field_count(), Some(1));
}

impl<M: Mode> Storage<M> {
    fn data_fields_pointer(&self) -> *const Payload<M> {
        let Data::Fields { values, .. } = &self.data else {
            panic!("not fields")
        };
        values.as_ptr()
    }
}

#[test]
fn variant_validates_all_declared_types_and_only_owns_active_fields() {
    let ty = PayloadType::variant(
        &[
            vec![],
            vec![PayloadType::text(), PayloadType::scalar(ScalarKind::I64)],
        ],
        limits(),
    )
    .unwrap();
    let wrong_tag = LocalPayload::variant(ty.clone(), 2, vec![local_i64(8)], limits()).unwrap_err();
    assert_eq!(wrong_tag.error, Error::InvalidVariant);
    assert_eq!(
        wrong_tag.input[0].view().scalar(),
        Some(ScalarValue::I64(8))
    );
    let wrong_count =
        LocalPayload::variant(ty.clone(), 1, vec![local_i64(9)], limits()).unwrap_err();
    assert_eq!(wrong_count.error, Error::ShapeMismatch);
    let wrong_type =
        LocalPayload::variant(ty.clone(), 1, vec![local_i64(1), local_i64(2)], limits())
            .unwrap_err();
    assert_eq!(wrong_type.error, Error::TypeMismatch);
    let empty = LocalPayload::variant(ty.clone(), 0, vec![], limits()).unwrap();
    assert_eq!(empty.view().variant_tag(), Some(0));
    assert_eq!(empty.view().field_count(), Some(0));
    let value = LocalPayload::variant(
        ty,
        1,
        vec![
            LocalPayload::text("active".into(), limits()).unwrap(),
            local_i64(42),
        ],
        limits(),
    )
    .unwrap();
    assert_eq!(value.view().variant_tag(), Some(1));
    assert_eq!(value.view().field(0).unwrap().text(), Some("active"));
    assert_eq!(
        value.view().field(1).unwrap().scalar(),
        Some(ScalarValue::I64(42))
    );
    let local_edge_type = PayloadType::shared(
        Family::Local,
        Strength::Weak,
        &PayloadType::scalar(ScalarKind::I64),
        limits(),
    )
    .unwrap();
    let nontransferable = PayloadType::variant(&[vec![], vec![local_edge_type]], limits()).unwrap();
    let rejected = TransferPayload::variant(nontransferable, 0, vec![], limits()).unwrap_err();
    assert_eq!(rejected.error, Error::NotTransferable);
}

#[test]
fn shape_and_family_rejections_preserve_incoming_strong_obligation() {
    let owner = LocalStrong::new(local_i64(71), limits()).unwrap();
    let wrong =
        PayloadType::shared(Family::Atomic, Strength::Strong, owner.ty(), limits()).unwrap();
    let rejected =
        LocalPayload::edge(wrong, ConfinedEdge::LocalStrong(owner), limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    let ConfinedEdge::LocalStrong(owner) = rejected.input else {
        panic!("wrong obligation")
    };
    let wrong = PayloadType::shared(Family::Local, Strength::Weak, owner.ty(), limits()).unwrap();
    let rejected =
        LocalPayload::edge(wrong, ConfinedEdge::LocalStrong(owner), limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    let ConfinedEdge::LocalStrong(owner) = rejected.input else {
        panic!("wrong obligation")
    };
    let wrong = PayloadType::shared(
        Family::Local,
        Strength::Strong,
        &PayloadType::text(),
        limits(),
    )
    .unwrap();
    let rejected =
        LocalPayload::edge(wrong, ConfinedEdge::LocalStrong(owner), limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    let edge = local_edge(rejected.input);
    let schema = PayloadType::record(&[edge.ty().clone(), PayloadType::text()], limits()).unwrap();
    let rejected = LocalPayload::record(schema, vec![edge], limits()).unwrap_err();
    assert_eq!(rejected.error, Error::ShapeMismatch);
    let edge = rejected.input.into_iter().next().unwrap();
    let Leaf::Edge(ConfinedEdge::LocalStrong(owner)) = edge.into_leaf(limits()).unwrap() else {
        panic!("wrong edge")
    };
    let value = owner.try_unwrap(limits()).unwrap();
    assert_eq!(value.view().scalar(), Some(ScalarValue::I64(71)));
}

macro_rules! family_lifecycle {
    ($name:ident, $strong:ident, $weak:ident, $value:expr) => {
        #[test]
        fn $name() {
            let owner = $strong::new($value, limits()).unwrap();
            let pointer = owner.payload() as *const _;
            let weak = owner.downgrade();
            let other = owner.retain();
            let failure = owner.try_unwrap(limits()).unwrap_err();
            assert_eq!(failure.error, Error::NotUnique);
            assert_eq!(failure.input.payload() as *const _, pointer);
            let upgraded = weak.upgrade().unwrap();
            assert_eq!(
                upgraded.payload().view().scalar(),
                Some(ScalarValue::I64(19))
            );
            drop(upgraded);
            drop(other);
            let low = Limits {
                max_nodes: 0,
                ..limits()
            };
            let failure = failure.input.try_unwrap(low).unwrap_err();
            assert_eq!(failure.error, Error::NodeLimit);
            assert_eq!(failure.input.payload() as *const _, pointer);
            assert!(weak.upgrade().is_some());
            let value = failure.input.try_unwrap(limits()).unwrap();
            assert!(weak.upgrade().is_none());
            let dead = weak.retain();
            assert_eq!(dead.ty(), &PayloadType::scalar(ScalarKind::I64));
            assert!(dead.upgrade().is_none());
            assert_eq!(value.view().scalar(), Some(ScalarValue::I64(19)));
            let empty = $weak::empty(PayloadType::scalar(ScalarKind::I64)).unwrap();
            assert!(empty.upgrade().is_none());
            assert!(empty.retain().upgrade().is_none());
        }
    };
}
family_lifecycle!(
    local_lifecycle_and_exact_failed_unwrap,
    LocalStrong,
    LocalWeak,
    local_i64(19)
);
family_lifecycle!(
    atomic_local_lifecycle_and_exact_failed_unwrap,
    AtomicLocalStrong,
    AtomicLocalWeak,
    local_i64(19)
);
family_lifecycle!(
    transfer_lifecycle_and_exact_failed_unwrap,
    AtomicStrong,
    AtomicWeak,
    transfer_i64(19)
);

#[test]
fn typed_empty_and_dead_weak_keep_exact_schema_and_transfer_restrictions() {
    let local_schema = PayloadType::shared(
        Family::Local,
        Strength::Weak,
        &PayloadType::scalar(ScalarKind::I64),
        limits(),
    )
    .unwrap();
    let rejected = AtomicWeak::empty(local_schema.clone()).unwrap_err();
    assert_eq!(rejected.error, Error::NotTransferable);
    assert_eq!(rejected.input, local_schema);
    assert!(
        LocalWeak::empty(local_schema.clone())
            .unwrap()
            .upgrade()
            .is_none()
    );
    assert!(
        AtomicLocalWeak::empty(local_schema)
            .unwrap()
            .upgrade()
            .is_none()
    );
    let owner = AtomicStrong::new(
        TransferPayload::text("alive".into(), limits()).unwrap(),
        limits(),
    )
    .unwrap();
    let weak = owner.downgrade();
    drop(owner);
    let wrong = PayloadType::shared(
        Family::Atomic,
        Strength::Weak,
        &PayloadType::bytes(),
        limits(),
    )
    .unwrap();
    let rejected = TransferPayload::edge(wrong, TransferEdge::Weak(weak), limits()).unwrap_err();
    assert_eq!(rejected.error, Error::TypeMismatch);
    let value = transfer_edge(rejected.input);
    let Some(TransferEdge::Weak(weak)) = value.view().edge() else {
        panic!("not weak")
    };
    assert_eq!(weak.ty(), &PayloadType::text());
    assert!(weak.upgrade().is_none());
}

#[test]
fn local_carrier_owns_transferable_atomic_edges_without_retain_or_family_conversion() {
    let owner = AtomicStrong::new(transfer_i64(53), limits()).unwrap();
    let weak = owner.downgrade();
    let edge = local_edge(ConfinedEdge::TransferStrong(owner));
    let weak_edge = local_edge(ConfinedEdge::TransferWeak(weak));
    let fields = vec![edge, weak_edge];
    let schema = record_type(&fields);
    let record = LocalPayload::record(schema, fields, limits()).unwrap();
    let mut fields = record.into_fields(limits()).unwrap();
    let weak = fields.pop().unwrap();
    let Leaf::Edge(ConfinedEdge::TransferStrong(owner)) =
        fields.pop().unwrap().into_leaf(limits()).unwrap()
    else {
        panic!("wrong edge")
    };
    assert_eq!(
        owner.try_unwrap(limits()).unwrap().view().scalar(),
        Some(ScalarValue::I64(53))
    );
    let Some(ConfinedEdge::TransferWeak(weak)) = weak.view().edge() else {
        panic!("wrong weak")
    };
    assert!(weak.upgrade().is_none());
}

#[test]
fn all_preflight_and_allocation_failures_preserve_incoming_storage() {
    let text = String::from("keep original bytes");
    let pointer = text.as_ptr();
    let low = Limits {
        max_bytes: 0,
        ..limits()
    };
    let rejected = LocalPayload::text(text, low).unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.as_ptr(), pointer);
    let payload = LocalPayload::text(rejected.input, limits()).unwrap();
    fail_after(Some(0));
    let result = LocalStrong::new(payload, limits());
    fail_after(None);
    let rejected = result.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert_eq!(rejected.input.view().text().unwrap().as_ptr(), pointer);
    let payload = rejected.input;
    let fields = vec![payload];
    let schema = record_type(&fields);
    fail_after(Some(0));
    let result = LocalPayload::record(schema, fields, limits());
    fail_after(None);
    let rejected = result.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert_eq!(rejected.input[0].view().text().unwrap().as_ptr(), pointer);
    let owner = AtomicStrong::new(transfer_i64(61), limits()).unwrap();
    let schema =
        PayloadType::shared(Family::Atomic, Strength::Strong, owner.ty(), limits()).unwrap();
    fail_after(Some(0));
    let result = TransferPayload::edge(schema, TransferEdge::Strong(owner), limits());
    fail_after(None);
    let rejected = result.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    let TransferEdge::Strong(owner) = rejected.input else {
        panic!("wrong obligation")
    };
    assert_eq!(
        owner.try_unwrap(limits()).unwrap().view().scalar(),
        Some(ScalarValue::I64(61))
    );
}

#[test]
fn primitive_carriers_do_not_allocate_and_sharing_adds_only_the_control_block() {
    let text = String::from("already owned");
    let bytes = vec![0, 254, 255];
    fail_after(Some(0));
    let (scalar, text, bytes) = {
        let _guard = NoAlloc::new();
        (
            LocalPayload::scalar(ScalarValue::I64(1), limits()).unwrap(),
            LocalPayload::text(text, limits()).unwrap(),
            TransferPayload::bytes(bytes, limits()).unwrap(),
        )
    };
    fail_after(None);
    assert_eq!(scalar.view().scalar(), Some(ScalarValue::I64(1)));
    assert_eq!(text.view().text(), Some("already owned"));
    assert_eq!(bytes.view().bytes(), Some(&[0, 254, 255][..]));
    fail_after(Some(1));
    let shared = AtomicStrong::new(bytes, limits());
    fail_after(None);
    let shared = shared.unwrap();
    assert_eq!(shared.payload().view().bytes(), Some(&[0, 254, 255][..]));
}

#[test]
fn admission_boundaries_and_failed_extraction_keep_owned_values() {
    let mut bytes = Vec::with_capacity(16);
    bytes.extend_from_slice(&[1, 2, 3]);
    let capacity = bytes.capacity();
    let pointer = bytes.as_ptr();
    let low = Limits {
        max_bytes: capacity - 1,
        ..limits()
    };
    let rejected = TransferPayload::bytes(bytes, low).unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.as_ptr(), pointer);
    let exact = Limits {
        max_bytes: capacity,
        max_nodes: 1,
        max_type_nodes: 1,
    };
    let bytes = TransferPayload::bytes(rejected.input, exact).unwrap();
    assert_eq!(bytes.view().bytes(), Some(&[1, 2, 3][..]));
    let fields = vec![local_i64(1), local_i64(2)];
    let ty = record_type(&fields);
    let rejected = LocalPayload::record(
        ty.clone(),
        fields,
        Limits {
            max_nodes: 2,
            ..limits()
        },
    )
    .unwrap_err();
    assert_eq!(rejected.error, Error::NodeLimit);
    let rejected = LocalPayload::record(
        ty.clone(),
        rejected.input,
        Limits {
            max_type_nodes: 2,
            ..limits()
        },
    )
    .unwrap_err();
    assert_eq!(rejected.error, Error::TypeLimit);
    let record = LocalPayload::record(ty, rejected.input, limits()).unwrap();
    let rejected = record.into_leaf(limits()).unwrap_err();
    assert_eq!(rejected.error, Error::NotLeaf);
    let rejected = rejected
        .input
        .into_fields(Limits {
            max_nodes: 2,
            ..limits()
        })
        .unwrap_err();
    assert_eq!(rejected.error, Error::NodeLimit);
    let fields = rejected.input.into_fields(limits()).unwrap();
    assert_eq!(fields[0].view().scalar(), Some(ScalarValue::I64(1)));
    assert_eq!(fields[1].view().scalar(), Some(ScalarValue::I64(2)));
    let rejected = local_i64(7).into_fields(limits()).unwrap_err();
    assert_eq!(rejected.error, Error::NotAggregate);
    assert_eq!(rejected.input.view().scalar(), Some(ScalarValue::I64(7)));
}

#[test]
fn atomic_control_allocation_failure_returns_actual_owned_payload() {
    let local = LocalPayload::bytes(vec![6, 7], limits()).unwrap();
    let transfer = TransferPayload::text("transfer".into(), limits()).unwrap();
    fail_after(Some(0));
    let local = AtomicLocalStrong::new(local, limits());
    fail_after(None);
    let rejected = local.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert_eq!(rejected.input.view().bytes(), Some(&[6, 7][..]));
    let local = AtomicLocalStrong::new(rejected.input, limits()).unwrap();
    assert_eq!(
        local.try_unwrap(limits()).unwrap().view().bytes(),
        Some(&[6, 7][..])
    );
    fail_after(Some(0));
    let transfer = AtomicStrong::new(transfer, limits());
    fail_after(None);
    let rejected = transfer.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert_eq!(rejected.input.view().text(), Some("transfer"));
    let transfer = AtomicStrong::new(rejected.input, limits()).unwrap();
    assert_eq!(
        transfer.try_unwrap(limits()).unwrap().view().text(),
        Some("transfer")
    );
}

#[test]
fn metadata_staging_failure_preserves_retained_identity_and_checks_overflow() {
    let child = PayloadType::record(&[PayloadType::text()], limits()).unwrap();
    for failure in 0..2 {
        fail_after(Some(failure));
        let result = PayloadType::record(std::slice::from_ref(&child), limits());
        fail_after(None);
        assert_eq!(result.unwrap_err(), Error::Allocation);
        let fields = child.field_types(None).unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields.get(0), Some(PayloadType::text().as_ref()));
    }
    let alternatives = vec![vec![child.clone()], vec![child.clone()]];
    for failure in 0..4 {
        fail_after(Some(failure));
        let result = PayloadType::variant(&alternatives, limits());
        fail_after(None);
        assert_eq!(result.unwrap_err(), Error::Allocation);
        let fields = child.field_types(None).unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields.get(0), Some(PayloadType::text().as_ref()));
    }
    let low = Limits {
        max_type_nodes: 1,
        ..limits()
    };
    assert_eq!(
        PayloadType::record(std::slice::from_ref(&child), low).unwrap_err(),
        Error::TypeLimit
    );
    assert_eq!(
        PayloadType::variant(&[], limits()).unwrap_err(),
        Error::InvalidVariant
    );
    let unlimited = Limits {
        max_nodes: usize::MAX,
        max_bytes: usize::MAX,
        max_type_nodes: usize::MAX,
    };
    let mut ty = PayloadType::scalar(ScalarKind::I64);
    for _ in 0..usize::BITS - 1 {
        ty = PayloadType::record(&[ty.clone(), ty.clone()], unlimited).unwrap();
    }
    assert_eq!(ty.logical_nodes(), usize::MAX);
    assert_eq!(
        PayloadType::record(&[ty.clone(), ty.clone()], unlimited).unwrap_err(),
        Error::Overflow
    );
}

#[test]
fn extraction_and_unique_claim_succeed_without_post_claim_allocation() {
    let fields = vec![
        local_i64(3),
        LocalPayload::bytes(vec![4, 5], limits()).unwrap(),
    ];
    let ty = record_type(&fields);
    let value = LocalPayload::record(ty, fields, limits()).unwrap();
    let owner = LocalStrong::new(value, limits()).unwrap();
    let weak = owner.downgrade();
    fail_after(Some(0));
    let (value, fields) = {
        let _guard = NoAlloc::new();
        let value = owner.try_unwrap(limits()).unwrap();
        let fields = value.into_fields(limits()).unwrap();
        let value = fields[0].view().scalar();
        (value, fields)
    };
    fail_after(None);
    assert_eq!(value, Some(ScalarValue::I64(3)));
    assert_eq!(fields[1].view().bytes(), Some(&[4, 5][..]));
    assert!(weak.upgrade().is_none());
}

#[test]
fn mixed_family_teardown_is_reverse_initialized_order_and_allocation_free() {
    TEARDOWN.with(|trace| trace.borrow_mut().1 = 0);
    let local = LocalStrong::new(
        label(LocalPayload::text("local".into(), limits()).unwrap(), 1),
        limits(),
    )
    .unwrap();
    let atomic = AtomicLocalStrong::new(
        label(LocalPayload::bytes(vec![2], limits()).unwrap(), 2),
        limits(),
    )
    .unwrap();
    let transfer = AtomicStrong::new(label(transfer_i64(3), 3), limits()).unwrap();
    let local_observer = local.downgrade();
    let atomic_observer = atomic.downgrade();
    let transfer_observer = transfer.downgrade();
    let fields = vec![
        label(local_edge(ConfinedEdge::LocalWeak(local.downgrade())), 10),
        label(local_edge(ConfinedEdge::LocalStrong(local)), 11),
        label(local_edge(ConfinedEdge::AtomicWeak(atomic.downgrade())), 12),
        label(local_edge(ConfinedEdge::AtomicStrong(atomic)), 13),
        label(
            local_edge(ConfinedEdge::TransferWeak(transfer.downgrade())),
            14,
        ),
        label(local_edge(ConfinedEdge::TransferStrong(transfer)), 15),
    ];
    let ty = record_type(&fields);
    let record = label(LocalPayload::record(ty, fields, limits()).unwrap(), 20);
    fail_after(Some(0));
    {
        let _guard = NoAlloc::new();
        drop(record);
    }
    fail_after(None);
    TEARDOWN.with(|trace| {
        let trace = trace.borrow();
        assert_eq!(&trace.0[..trace.1], &[3, 15, 14, 2, 13, 12, 1, 11, 10, 20]);
    });
    assert!(local_observer.upgrade().is_none());
    assert!(atomic_observer.upgrade().is_none());
    assert!(transfer_observer.upgrade().is_none());
}

#[test]
fn deep_mixed_aggregate_and_shared_chain_uses_no_recursive_stack_or_drop_allocation() {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let leaf = LocalStrong::new(
                LocalPayload::text("bottom".into(), limits()).unwrap(),
                limits(),
            )
            .unwrap();
            let weak = leaf.downgrade();
            let mut value = local_edge(ConfinedEdge::LocalStrong(leaf));
            for index in 0..30_000 {
                value = match index % 3 {
                    0 => {
                        let fields = vec![value];
                        let ty = record_type(&fields);
                        LocalPayload::record(ty, fields, limits()).unwrap()
                    }
                    1 => local_edge(ConfinedEdge::AtomicStrong(
                        AtomicLocalStrong::new(value, limits()).unwrap(),
                    )),
                    _ => local_edge(ConfinedEdge::LocalStrong(
                        LocalStrong::new(value, limits()).unwrap(),
                    )),
                };
            }
            fail_after(Some(0));
            {
                let _guard = NoAlloc::new();
                drop(value);
            }
            fail_after(None);
            assert!(weak.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_transfer_chain_and_schema_retirement_are_nonrecursive() {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let owner = AtomicStrong::new(transfer_i64(101), limits()).unwrap();
            let weak = owner.downgrade();
            let mut value = transfer_edge(TransferEdge::Strong(owner));
            for _ in 0..20_000 {
                value = transfer_edge(TransferEdge::Strong(
                    AtomicStrong::new(value, limits()).unwrap(),
                ));
            }
            fail_after(Some(0));
            {
                let _guard = NoAlloc::new();
                drop(value);
            }
            fail_after(None);
            assert!(weak.upgrade().is_none());
            let mut ty = PayloadType::text();
            for _ in 0..30_000 {
                ty = PayloadType::record(&[ty], limits()).unwrap();
            }
            fail_after(Some(0));
            {
                let _guard = NoAlloc::new();
                drop(ty);
            }
            fail_after(None);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn active_variant_fields_teardown_in_reverse_order_without_allocation() {
    TEARDOWN.with(|trace| trace.borrow_mut().1 = 0);
    let fields = vec![label(local_i64(1), 1), label(local_i64(2), 2)];
    let ty = PayloadType::variant(
        &[vec![], vec![fields[0].ty().clone(), fields[1].ty().clone()]],
        limits(),
    )
    .unwrap();
    let value = label(LocalPayload::variant(ty, 1, fields, limits()).unwrap(), 3);
    fail_after(Some(0));
    {
        let _guard = NoAlloc::new();
        drop(value);
    }
    fail_after(None);
    TEARDOWN.with(|trace| {
        let trace = trace.borrow();
        assert_eq!(&trace.0[..trace.1], &[2, 1, 3]);
    });
}

#[test]
fn transferable_rust_bounds_and_actual_cross_thread_publication() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<TransferPayload>();
    send_sync::<AtomicStrong>();
    send_sync::<AtomicWeak>();
    send_sync::<PayloadType>();
    let fields = vec![
        TransferPayload::text("published".into(), limits()).unwrap(),
        TransferPayload::bytes(vec![9, 8, 7], limits()).unwrap(),
    ];
    let ty = record_type(&fields);
    let owner = AtomicStrong::new(
        TransferPayload::record(ty, fields, limits()).unwrap(),
        limits(),
    )
    .unwrap();
    let weak = owner.downgrade();
    let returned = thread::spawn(move || {
        assert_eq!(
            owner.payload().view().field(0).unwrap().text(),
            Some("published")
        );
        assert_eq!(
            owner.payload().view().field(1).unwrap().bytes(),
            Some(&[9, 8, 7][..])
        );
        owner
    })
    .join()
    .unwrap();
    let value = returned.try_unwrap(limits()).unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(value.view().field(0).unwrap().text(), Some("published"));
}

#[test]
fn concurrent_upgrade_unwrap_and_final_release_preserve_observed_values() {
    for _ in 0..64 {
        let owner = AtomicStrong::new(transfer_i64(83), limits()).unwrap();
        let weak = owner.downgrade();
        let barrier = Arc::new(Barrier::new(2));
        let other_barrier = barrier.clone();
        let worker = thread::spawn(move || {
            other_barrier.wait();
            weak.upgrade().inspect(|owner| {
                assert_eq!(owner.payload().view().scalar(), Some(ScalarValue::I64(83)));
            })
        });
        barrier.wait();
        let result = owner.try_unwrap(limits());
        let upgraded = worker.join().unwrap();
        match result {
            Ok(value) => {
                assert!(upgraded.is_none());
                assert_eq!(value.view().scalar(), Some(ScalarValue::I64(83)));
            }
            Err(rejected) => {
                assert_eq!(rejected.error, Error::NotUnique);
                let upgraded = upgraded.unwrap();
                assert_eq!(
                    upgraded.payload().view().scalar(),
                    Some(ScalarValue::I64(83))
                );
                drop(upgraded);
                assert_eq!(
                    rejected.input.try_unwrap(limits()).unwrap().view().scalar(),
                    Some(ScalarValue::I64(83))
                );
            }
        }
    }
}

#[test]
fn recursive_schema_views_and_actual_carrier_retirement_allocate_nothing() {
    let schema = PayloadSchema::new(
        vec![
            SchemaDefinition::Record(vec![1, 2]),
            SchemaDefinition::Scalar(ScalarKind::I64),
            SchemaDefinition::Shared {
                family: Family::Atomic,
                strength: Strength::Weak,
                payload: 0,
            },
        ],
        SchemaLimits::default(),
    )
    .unwrap();
    let ty = schema.get(0).unwrap().to_owned();
    let weak_type = ty.field_types(None).unwrap().get(1).unwrap().to_owned();
    let weak = AtomicWeak::empty(ty.clone()).unwrap();
    let edge =
        TransferPayload::edge(weak_type.clone(), TransferEdge::Weak(weak), limits()).unwrap();
    let value =
        TransferPayload::record(ty.clone(), vec![transfer_i64(71), edge], limits()).unwrap();
    let owner = AtomicStrong::new(value, limits()).unwrap();
    let weak = owner.downgrade();
    drop(schema);
    fail_after(Some(0));
    {
        let _guard = NoAlloc::new();
        let fields = ty.field_types(None).unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(
            fields.get(0),
            Some(PayloadType::scalar(ScalarKind::I64).as_ref())
        );
        assert_eq!(
            fields.get(1).unwrap().shared_payload_type(),
            Some(ty.as_ref())
        );
        assert_eq!(weak_type.shared_payload_type(), Some(ty.as_ref()));
        drop(owner);
        assert!(weak.upgrade().is_none());
        drop(weak);
        drop(weak_type);
        drop(ty);
    }
    fail_after(None);
}

#[test]
fn flat_deep_recursive_schema_and_payload_drop_without_stack_growth_or_allocation() {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let count = 30_000;
            let mut definitions = Vec::with_capacity(count);
            for index in 0..count - 1 {
                definitions.push(SchemaDefinition::Record(vec![index + 1]));
            }
            definitions.push(SchemaDefinition::Shared {
                family: Family::Atomic,
                strength: Strength::Weak,
                payload: 0,
            });
            let schema = PayloadSchema::new(
                definitions,
                SchemaLimits {
                    max_nodes: count,
                    max_edges: count,
                    max_bytes: 64 * 1024 * 1024,
                    max_work: 1_000_000,
                },
            )
            .unwrap();
            let root = schema.get(0).unwrap().to_owned();
            let weak_type = schema.get(count - 1).unwrap().to_owned();
            let weak = AtomicWeak::empty(root.clone()).unwrap();
            let mut value =
                TransferPayload::edge(weak_type, TransferEdge::Weak(weak), limits()).unwrap();
            for index in (0..count - 1).rev() {
                value = TransferPayload::record(
                    schema.get(index).unwrap().to_owned(),
                    vec![value],
                    limits(),
                )
                .unwrap();
            }
            assert_eq!(value.ty(), &root);
            drop(schema);
            drop(root);
            fail_after(Some(0));
            {
                let _guard = NoAlloc::new();
                drop(value);
            }
            fail_after(None);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn flat_graph_failures_never_publish_partial_storage_and_retry_builds_real_values() {
    let mut succeeded = false;
    for failure in 0..64 {
        let definitions = vec![
            SchemaDefinition::Record(vec![1, 2]),
            SchemaDefinition::Text,
            SchemaDefinition::Shared {
                family: Family::Atomic,
                strength: Strength::Weak,
                payload: 0,
            },
        ];
        fail_after(Some(failure));
        let result = PayloadSchema::new(definitions, SchemaLimits::default());
        fail_after(None);
        let schema = match result {
            Err(SchemaError::Allocation) => continue,
            Err(error) => panic!("unexpected schema admission: {error:?}"),
            Ok(schema) => schema,
        };
        let ty = schema.get(0).unwrap().to_owned();
        let edge_type = ty.field_types(None).unwrap().get(1).unwrap().to_owned();
        let edge = TransferPayload::edge(
            edge_type,
            TransferEdge::Weak(AtomicWeak::empty(ty.clone()).unwrap()),
            limits(),
        )
        .unwrap();
        let value = TransferPayload::record(
            ty,
            vec![
                TransferPayload::text("retained".into(), limits()).unwrap(),
                edge,
            ],
            limits(),
        )
        .unwrap();
        assert_eq!(value.view().field(0).unwrap().text(), Some("retained"));
        succeeded = true;
        break;
    }
    assert!(succeeded);
}

#[test]
fn flat_graph_limits_and_invalid_links_reject_before_value_admission() {
    for limits in [
        SchemaLimits {
            max_nodes: 1,
            ..SchemaLimits::default()
        },
        SchemaLimits {
            max_edges: 0,
            ..SchemaLimits::default()
        },
        SchemaLimits {
            max_bytes: 1,
            ..SchemaLimits::default()
        },
        SchemaLimits {
            max_work: 1,
            ..SchemaLimits::default()
        },
    ] {
        assert!(
            PayloadSchema::new(
                vec![SchemaDefinition::Record(vec![1]), SchemaDefinition::Text],
                limits
            )
            .is_err()
        );
    }
    assert!(matches!(
        PayloadSchema::new(
            vec![SchemaDefinition::Record(vec![1])],
            SchemaLimits::default()
        ),
        Err(SchemaError::InvalidReference)
    ));
    assert!(matches!(
        PayloadSchema::new(
            vec![SchemaDefinition::Variant(vec![])],
            SchemaLimits::default()
        ),
        Err(SchemaError::EmptyVariant)
    ));
}

#[test]
fn unpublished_shell_allocates_before_any_affine_source_move() {
    let mut child = Some(LocalStrong::new(local_i64(67), limits()).unwrap());
    let weak = child.as_ref().unwrap().downgrade();
    let ty = PayloadType::shared(
        Family::Local,
        Strength::Strong,
        child.as_ref().unwrap().ty(),
        limits(),
    )
    .unwrap();
    let shell = LocalPayload::reserve_leaf(ty, 0, limits()).unwrap();
    fail_after(Some(0));
    let rejected = LocalStrong::new_prepared(shell, limits(), |shell| {
        shell.fill_reserved_leaf(Leaf::Edge(ConfinedEdge::LocalStrong(child.take().unwrap())));
    });
    fail_after(None);
    let rejected = rejected.unwrap_err();
    assert_eq!(rejected.error, Error::Allocation);
    assert!(
        child.is_some(),
        "failed host reservation must not invoke source move"
    );
    drop(rejected.input);
    let extracted = child.take().unwrap().try_unwrap(limits()).unwrap();
    assert_eq!(extracted.view().scalar(), Some(ScalarValue::I64(67)));
    assert!(weak.upgrade().is_none());
}

#[test]
fn reserved_nested_fill_and_real_retirement_do_not_allocate() {
    let mut child = Some(AtomicLocalStrong::new(local_i64(79), limits()).unwrap());
    let weak = child.as_ref().unwrap().downgrade();
    let edge_type = PayloadType::shared(
        Family::Atomic,
        Strength::Strong,
        child.as_ref().unwrap().ty(),
        limits(),
    )
    .unwrap();
    let record_type = PayloadType::record(std::slice::from_ref(&edge_type), limits()).unwrap();
    let edge = LocalPayload::reserve_leaf(edge_type, 0, limits()).unwrap();
    let shell = LocalPayload::record(record_type, vec![edge], limits()).unwrap();
    let parent = LocalStrong::new_prepared(shell, limits(), |shell| {
        let _no_alloc = NoAlloc::new();
        shell
            .reserved_field_mut(0)
            .fill_reserved_leaf(Leaf::Edge(ConfinedEdge::AtomicStrong(
                child.take().unwrap(),
            )));
    })
    .unwrap();
    assert!(child.is_none());
    let payload = parent.try_unwrap(limits()).unwrap();
    assert_eq!(
        payload.view().field(0).unwrap().ty().kind(),
        PayloadKind::Shared(Family::Atomic, Strength::Strong)
    );
    {
        let _no_alloc = NoAlloc::new();
        drop(payload);
    }
    assert!(
        weak.upgrade().is_none(),
        "iterative carrier drain must release the real nested strong"
    );
}
