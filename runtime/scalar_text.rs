// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Fixed-capacity scalar formatting shared by checked native and Wasm output.

use std::fmt;

pub(super) const CAPACITY: usize = 512;

pub(super) struct ScalarText {
    pub(super) bytes: [u8; CAPACITY],
    pub(super) length: usize,
}

impl fmt::Write for ScalarText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self
            .length
            .checked_add(value.len())
            .filter(|end| *end <= self.bytes.len())
            .ok_or(fmt::Error)?;
        self.bytes[self.length..end].copy_from_slice(value.as_bytes());
        self.length = end;
        Ok(())
    }
}
