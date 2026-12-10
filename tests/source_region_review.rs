#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::check::LanguageProfile;

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
}

#[test]
fn loop_updated_condition_cannot_publish_a_wrong_returned_payload_root() {
    let source = "word choose generic [T] where [T Copy] \
        [bool in LocalShared[Text] in LocalShared[Text] -- in arg1.payload Text] \
        effects [trap nontermination-possible] { \
            let b let a let flag flag if {} else {trap} \
            flag while {dup} {drop false} \
            if {a local.shared.payload[Text]} else {b local.shared.payload[Text]} \
        } fn main() effects [] {}";
    assert!(compile(source).is_err());
}

#[test]
fn loop_updated_local_variant_cannot_hide_consumption_of_a_borrowed_input() {
    let source = "enum U {Empty i64, Full Text} record R {item U} \
        word bad generic [T] where [T Copy] [in LocalShared[Text] bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let h 0 enum.new U Empty record.new R let r \
            flag while {dup} {drop false \"x\" enum.new U Full r field.replace R item} \
            drop r field.borrow R item in \
            enum.match U {Empty {drop} Full {drop h local.shared.drop[Text]}} \
            r drop \
        } fn main() effects [] {}";
    assert!(compile(source).is_err());
}

#[test]
fn loop_updated_condition_can_return_an_owned_handle_without_forging_a_loan() {
    let source = "word choose generic [T] where [] \
        [bool in LocalShared[T] in LocalShared[T] -- LocalShared[T]] \
        effects [trap nontermination-possible] { \
            let b let a let flag flag if {} else {trap} \
            flag while {dup} {drop false} \
            if {a local.shared.retain[T]} else {b local.shared.retain[T]} \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_can_renew_owned_payloads_without_changing_local_variant_selection() {
    let source = "enum U {Empty i64, Full Text} record R {item U} \
        word good generic [T] where [T Copy] [in LocalShared[Text] bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let h \"initial\" enum.new U Full record.new R let r \
            flag while {dup} {drop false \"next\" enum.new U Full r field.replace R item} \
            drop r field.borrow R item in \
            enum.match U {Empty {drop} Full {drop h local.shared.payload[Text] text.len drop}} \
            r drop \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_preserves_guards_on_unchanged_scalar_bindings() {
    let source = "word choose generic [T] where [T Copy] \
        [bool in LocalShared[Text] in LocalShared[Text] bool -- in arg1.payload Text] \
        effects [trap nontermination-possible] { \
            let step let b let a let flag flag if {} else {trap} \
            step while {dup} {drop false} drop \
            flag if {a local.shared.payload[Text]} else {b local.shared.payload[Text]} \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_backedges_preserve_selected_shapes_of_original_inputs() {
    let source = "enum U {Empty i64, Full Text} record R {item U} \
        word edit generic [T] where [T Copy] [inout R bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let r \
            flag while {dup} {drop false \"x\" enum.new U Full r field.replace R item} \
            drop \
        } fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "O200");
}

#[test]
fn loop_preserves_aliases_between_equal_scalar_positions() {
    let source = "word choose generic [T] where [T Copy] \
        [bool in LocalShared[Text] in LocalShared[Text] -- in arg1.payload Text] \
        effects [trap nontermination-possible] { \
            let b let a dup while {dup} {drop drop false dup} \
            if {if {a local.shared.payload[Text]} else {b local.shared.payload[Text]}} \
            else {if {b local.shared.payload[Text]} else {a local.shared.payload[Text]}} \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_renewal_preserves_payload_tags_shared_by_all_incoming_owners() {
    let source = "enum U {Empty i64, Full Text} record R {item LocalShared[U]} \
        word good generic [T] where [T Copy] [in LocalShared[Text] bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let h \"initial\" enum.new U Full local.shared.new[U] record.new R let r \
            flag while {dup} {drop false \
                r field.borrow R item in local.shared.payload[U] \
                enum.match U {Empty {drop h local.shared.drop[Text]} Full {drop}} \
                \"next\" enum.new U Full local.shared.new[U] r field.replace R item \
            } drop r drop \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_scalar_aliases_split_when_a_backedge_changes_only_one_copy() {
    let source = "word choose generic [T] where [T Copy] \
        [bool bool in LocalShared[Text] in LocalShared[Text] -- in arg2.payload Text] \
        effects [trap nontermination-possible] { \
            let b let a let select dup while {dup} { \
                drop drop select if {false dup} else {false true} \
            } \
            if {if {a local.shared.payload[Text]} else {b local.shared.payload[Text]}} \
            else {if {b local.shared.payload[Text]} else {a local.shared.payload[Text]}} \
        } fn main() effects [] {}";
    assert!(compile(source).is_err());
}

#[test]
fn loop_renewal_keeps_payload_tags_common_to_multiple_backedges() {
    let source = "enum U {Empty i64, Full Text} record R {item LocalShared[U]} \
        word good generic [T] where [T Copy] [in LocalShared[Text] bool bool --] \
        effects [allocation trap nontermination-possible] { \
            let select let flag let h \
            \"initial\" enum.new U Full local.shared.new[U] record.new R let r \
            flag while {dup} {drop false \
                r field.borrow R item in local.shared.payload[U] \
                enum.match U {Empty {drop h local.shared.drop[Text]} Full {drop}} \
                select if {\"first\" enum.new U Full local.shared.new[U]} \
                    else {\"next\" enum.new U Full local.shared.new[U]} \
                r field.replace R item \
            } drop r drop \
        } fn main() effects [] {}";
    compile(source).unwrap();
}

#[test]
fn loop_renewal_drops_payload_tags_not_shared_by_every_backedge() {
    let source = "enum U {Empty i64, Full Text} record R {item LocalShared[U]} \
        word bad generic [T] where [T Copy] [in LocalShared[Text] bool bool --] \
        effects [allocation trap nontermination-possible] { \
            let select let flag let h \
            \"initial\" enum.new U Full local.shared.new[U] record.new R let r \
            flag while {dup} {drop false \
                r field.borrow R item in local.shared.payload[U] \
                enum.match U {Empty {drop h local.shared.drop[Text]} Full {drop}} \
                select if {\"next\" enum.new U Full local.shared.new[U]} \
                    else {0 enum.new U Empty local.shared.new[U]} \
                r field.replace R item \
            } drop r drop \
        } fn main() effects [] {}";
    assert!(compile(source).is_err());
}

#[test]
fn condition_payload_replacement_cannot_hide_borrowed_owner_consumption() {
    let source = "enum U {Empty i64, Full Text} record R {item LocalShared[U]} \
        word bad generic [T] where [T Copy] [in LocalShared[Text] bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let h 0 enum.new U Empty local.shared.new[U] record.new R let r \
            flag while {\"condition\" enum.new U Full local.shared.new[U] r field.replace R item dup} \
                {drop false 0 enum.new U Empty local.shared.new[U] r field.replace R item} \
            drop r field.borrow R item in local.shared.payload[U] \
            enum.match U {Empty {drop} Full {drop h local.shared.drop[Text]}} r drop \
        } fn main() effects [] {}";
    assert!(compile(source).is_err());
}

#[test]
fn condition_payload_replacement_preserves_actual_exit_selection() {
    let source = "enum U {Empty i64, Full Text} record R {item LocalShared[U]} \
        word good generic [T] where [T Copy] [in LocalShared[Text] bool --] \
        effects [allocation trap nontermination-possible] { \
            let flag let h \"initial\" enum.new U Full local.shared.new[U] record.new R let r \
            flag while {0 enum.new U Empty local.shared.new[U] r field.replace R item dup} \
                {drop false \"next\" enum.new U Full local.shared.new[U] r field.replace R item} \
            drop r field.borrow R item in local.shared.payload[U] \
            enum.match U {Empty {drop} Full {drop h local.shared.drop[Text]}} r drop \
        } fn main() effects [] {}";
    compile(source).unwrap();
}
