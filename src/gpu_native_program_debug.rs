//! Private program-level native debug bundle (`native-program-lines-v1`).
//!
//! A [`NativeProgram::debug_profile`] program is built through the same pinned llc and ptxas
//! as the ordinary program, with `!dbg` locations over every generated kernel and
//! `--generate-line-info` in the native assembler policy. This module inspects every image
//! with pinned nvdisasm and publishes one new-only private directory: one per-kernel bundle
//! produced by the existing single-image publisher, the exact Khan source snapshot when a
//! checked source witness produced the program, and a program receipt that binds every
//! kernel image digest, the program digest and the pass plan. Publication is not a device
//! execution or profiler certificate.
use crate::gpu::{NativeGpuInspection, json};
use crate::gpu_native_collective::{CompiledNativeProgram, ResourceRole};
use crate::source::{Diagnostic, Span};
use std::{fs, io::Write, path::Path};

fn error(message: &str) -> Diagnostic {
    Diagnostic::new("E0512", message, Span::default())
}
fn io(error: std::io::Error) -> Diagnostic {
    Diagnostic::new("E0512", error.to_string(), Span::default())
}

/// Actual pinned disassembler output for every kernel image of one debug program.
#[derive(Clone, Debug)]
pub struct NativeProgramInspection {
    kernels: Vec<NativeGpuInspection>,
}
impl NativeProgramInspection {
    /// One inspection per kernel, in program kernel order.
    pub fn kernels(&self) -> &[NativeGpuInspection] {
        &self.kernels
    }
}

fn create_new(path: &Path, bytes: &[u8]) -> Result<(), Diagnostic> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(io)
}

impl CompiledNativeProgram {
    /// Disassemble every kernel image with line information and check that the SASS
    /// carries only sealed filename and line annotations for its own kernel.
    pub fn inspect_debug(&self, nvdisasm: &Path) -> Result<NativeProgramInspection, Diagnostic> {
        if !self.program().is_debug() {
            return Err(error(
                "native program was not built with the private debug profile",
            ));
        }
        let kernels = self
            .images()
            .iter()
            .map(|image| image.inspect_debug(nvdisasm))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(NativeProgramInspection { kernels })
    }

    /// Publish into a newly reserved private directory (mode 0700, create-new files 0600);
    /// an existing directory or symlink destination fails and nothing is overwritten.
    pub fn publish_debug_bundle(
        &self,
        destination: &Path,
        inspection: &NativeProgramInspection,
    ) -> Result<(), Diagnostic> {
        let program = self.program();
        if !program.is_debug() || inspection.kernels.len() != self.images().len() {
            return Err(error(
                "native program inspection does not match the debug program images",
            ));
        }
        let receipts = self
            .images()
            .iter()
            .zip(&inspection.kernels)
            .map(|(image, inspection)| image.debug_receipt(inspection))
            .collect::<Result<Vec<_>, _>>()?;
        let mut kernels = Vec::new();
        let mut directories = Vec::new();
        for (index, (image, receipt)) in self.images().iter().zip(&receipts).enumerate() {
            let debug = image
                .artifact()
                .debug_source()
                .ok_or_else(|| error("native image has no private debug profile"))?;
            let resources = image
                .assembler_resources()
                .ok_or_else(|| error("native image has no assembler resource evidence"))?;
            let directory = format!("kernel-{index:02}-{}", image.artifact().entry_point());
            kernels.push(format!(
                "{{\"index\":{index},\"directory\":{},\"workgroupSize\":{},\"entryPoint\":{},\"virtualFile\":{},\"llvmSha256\":{},\"ptxSha256\":{},\"cubinSha256\":{},\"lineMapSha256\":{},\"assemblerReportSha256\":{},\"sassSha256\":{},\"receiptSha256\":{},\"resources\":{{\"registers\":{},\"stackFrameBytes\":{},\"spillStoreBytes\":{},\"spillLoadBytes\":{}}}}}",
                json(&directory),
                image.artifact().workgroup_size(),
                json(image.artifact().entry_point()),
                json(debug.filename()),
                json(image.llvm_sha256()),
                json(image.ptx_sha256()),
                json(image.cubin_sha256()),
                json(&crate::digest::sha256_hex(debug.line_map().as_bytes())),
                json(&crate::digest::sha256_hex(
                    image.assembler_report().unwrap_or("").as_bytes()
                )),
                json(&crate::digest::sha256_hex(
                    inspection.kernels[index].sass().as_bytes()
                )),
                json(&crate::digest::sha256_hex(receipt.as_bytes())),
                resources.registers,
                resources.stack_frame_bytes,
                resources.spill_store_bytes,
                resources.spill_load_bytes
            ));
            directories.push(directory);
        }
        let passes = program
            .passes()
            .iter()
            .enumerate()
            .map(|(index, pass)| {
                format!(
                    "{{\"index\":{index},\"kernel\":{},\"directory\":{},\"grid\":[{},{},{}],\"logicalLength\":{},\"bindings\":[{}],\"scalars\":{}}}",
                    pass.kernel,
                    json(&directories[pass.kernel]),
                    pass.grid[0],
                    pass.grid[1],
                    pass.grid[2],
                    pass.logical_length,
                    pass.bindings
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                    json(&format!("{:?}", pass.scalars))
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let resources = program
            .resources()
            .iter()
            .map(|resource| {
                format!(
                    "{{\"role\":{},\"element\":{},\"elements\":{}}}",
                    json(match resource.role {
                        ResourceRole::Input => "input",
                        ResourceRole::Output => "output",
                        ResourceRole::Scratch => "scratch",
                    }),
                    json(resource.element.name()),
                    resource.elements
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let (khan_source, provenance) = match program.origin() {
            Some(origin) => (origin.json(), "checked-source-witness"),
            None => (
                "null".to_owned(),
                "fixed-generated-template-without-khan-source-word",
            ),
        };
        let receipt = format!(
            "{{\"schemaVersion\":1,\"kind\":\"khan-private-native-program-debug-bundle\",\"profile\":\"native-program-lines-v1\",\"family\":{},\"architecture\":{},\"programSha256\":{},\"programSourceSha256\":{},\"khanSource\":{khan_source},\"provenance\":{},\"resources\":[{resources}],\"kernels\":[{}],\"passes\":[{passes}],\"deviceExecution\":false,\"profilerQualification\":false}}\n",
            json(program.family().as_str()),
            json(program.architecture().name()),
            json(self.sha256()),
            json(program.source_sha256()),
            json(provenance),
            kernels.join(",")
        );
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(destination).map_err(io)?;
        let result = (|| {
            if let Some(origin) = program.origin() {
                create_new(
                    &destination.join(origin.filename()),
                    origin.source().as_bytes(),
                )?;
            }
            for ((image, inspection), directory) in self
                .images()
                .iter()
                .zip(&inspection.kernels)
                .zip(&directories)
            {
                image.publish_debug_bundle(&destination.join(directory), inspection)?;
            }
            create_new(
                &destination.join("program-receipt.json"),
                receipt.as_bytes(),
            )
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        result
    }
}
