use khan_common_vm::*;
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

struct CreatedOutput {
    path: PathBuf,
    file: fs::File,
    committed: bool,
}

impl CreatedOutput {
    fn create(path: PathBuf) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path,
            file,
            committed: false,
        })
    }

    #[cfg(unix)]
    fn rollback(&self) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        // Keep the descriptor open: its inode cannot be recycled during cleanup.
        // Do not follow a replacement symlink or unlink a different file.
        let owned = self.file.metadata()?;
        let current = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if !current.is_file() || current.dev() != owned.dev() || current.ino() != owned.ino() {
            return Err(io::Error::other(
                "output path changed; replacement left untouched",
            ));
        }
        fs::remove_file(&self.path)
    }

    #[cfg(not(unix))]
    fn rollback(&self) -> io::Result<()> {
        // Without a portable held-file identity, deletion could remove a replacement.
        Err(io::Error::other(
            "automatic rollback needs Unix file identity; created output may remain",
        ))
    }
}

impl Drop for CreatedOutput {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = self.rollback()
        {
            eprintln!("cannot roll back {}: {error}", self.path.display());
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() == 4 && args[0] == "run" && args[2] == "--trusted-sha256" {
        if args[3].len() != 64 || !args[3].bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("separate trusted digest must be 64 hex digits".into());
        }
        let digest: Vec<u8> = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&args[3][i..i + 2], 16))
            .collect::<Result<_, _>>()?;
        if fs::metadata(&args[1])?.len() > u64::from(MAX_IMAGE_BYTES) {
            return Err("image byte limit".into());
        }
        let bytes = fs::read(&args[1])?;
        let proof = verify(
            &bytes,
            TrustedDigest::from_trusted_source(digest.try_into().unwrap()),
        )?;
        let mut cpu = CpuSession::new(
            proof,
            LaunchDescriptor {
                lanes: 1,
                workgroup_size: 1,
                workgroups: [1, 1, 1],
                quantum: 64,
                fuel: 4096,
                generation: 1,
            },
            GuestMemory::empty(),
            None,
        )?;
        let mut out = cpu.run()?;
        while let Some(ticket) = out.continuation.take() {
            if out.fuel == 0 {
                break;
            }
            out = cpu
                .resume(ticket, &cpu.snapshot(), 0)
                .map_err(|e| e.error)?;
        }
        println!("{}", cpu.observation());
        return Ok(());
    }
    if args.len() != 6
        || args[0] != "build"
        || args[2] != "--target"
        || args[3] != "vm-cpu"
        || args[4] != "-o"
    {
        return Err("usage: common-vm build SOURCE --target vm-cpu -o IMAGE; common-vm run IMAGE --trusted-sha256 HEX".into());
    }
    let path = PathBuf::from(&args[1]);
    if fs::metadata(&path)?.len() > 1_048_576 {
        return Err("source byte limit".into());
    }
    let text = fs::read_to_string(path)?;
    let checked = khan::compile(&text).map_err(|e| format!("{e:?}"))?;
    if checked.profile() != khan::check::LanguageProfile::Legacy {
        return Err("source CLI requires the Legacy source profile".into());
    }
    let kir = khan::kir::lower(&checked).map_err(|e| format!("{e:?}"))?;
    let image = source::from_kir(&kir, "main")?;
    if !image.source_inputs().is_empty() {
        return Err("CLI requires zero source inputs; typed input register mapping is exposed by the library adapter".into());
    }
    let digest: String = image
        .trusted_digest()
        .bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    // Reserve both names before writing either file. Exclusive creation refuses
    // existing files, hard links, symlinks (including dangling links), and source aliases.
    let mut output = CreatedOutput::create(PathBuf::from(&args[5]))?;
    let sidecar_path = PathBuf::from(format!("{}.trusted-sha256", args[5]));
    let mut sidecar = CreatedOutput::create(sidecar_path)?;
    output.file.write_all(image.bytes())?;
    sidecar.file.write_all(digest.as_bytes())?;
    sidecar.file.write_all(b"\n")?;
    output.file.flush()?;
    sidecar.file.flush()?;
    output.committed = true;
    sidecar.committed = true;
    println!(
        "common32 source producer: {} bytes; trusted digest {digest}",
        image.bytes().len()
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod output_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rollback_removes_only_the_held_file_not_replacement_files_or_symlinks() {
        let root = env::temp_dir().join(format!("common-vm-rollback-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("output");

        let mut created = CreatedOutput::create(path.clone()).unwrap();
        created.file.write_all(b"incomplete output").unwrap();
        drop(created);
        assert!(!path.exists());

        let created = CreatedOutput::create(path.clone()).unwrap();
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"replacement file").unwrap();
        drop(created);
        assert_eq!(fs::read(&path).unwrap(), b"replacement file");
        fs::remove_file(&path).unwrap();

        let target = root.join("target");
        fs::write(&target, b"symlink target").unwrap();
        let created = CreatedOutput::create(path.clone()).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&target, &path).unwrap();
        drop(created);
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert_eq!(fs::read(&target).unwrap(), b"symlink target");
        fs::remove_file(&path).unwrap();

        let created = CreatedOutput::create(path.clone()).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("keep"), b"replacement directory").unwrap();
        drop(created);
        assert_eq!(
            fs::read(path.join("keep")).unwrap(),
            b"replacement directory"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
