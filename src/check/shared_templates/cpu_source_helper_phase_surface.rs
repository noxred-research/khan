//! Canonical SharedNew/SharedRetain/field-operation return continuations.
//! Callers prepare these frames before the first nested helper call. A borrowed
//! Rust local from the former body is never used as a resumable continuation.
