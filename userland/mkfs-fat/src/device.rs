//! What the kernel says of the disk that a volume is made on.
use std::{fs::File, io};

/// What a volume needs to know of its disk.
#[derive(Default)]
pub struct Facts {
    /// The sectors of 512 bytes in front of a partition.
    pub start: u64,
    /// The bytes of the disk that a partition is on.
    pub whole: Option<u64>,
    /// A whole disk of hardware that cannot be taken out. Windows looks for a
    /// table of partitions on it.
    pub is_built_in: bool,
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn facts(file: &File) -> io::Result<Facts> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let meta = file.metadata()?;
    if !meta.file_type().is_block_device() {
        return Ok(Facts::default());
    }
    let (major, minor) = bu_mount::device(meta.rdev());
    let dir = bu_probe::entry::sysfs(std::path::Path::new("/"), major, minor);
    // Loop devices, memory disks, and mappings are below devices/virtual.
    let place = dir.canonicalize().unwrap_or_default();
    let value = |name| {
        let text = std::fs::read_to_string(place.join(name)).ok()?;
        text.trim().parse::<u64>().ok()
    };
    if place.join("partition").exists() {
        return Ok(Facts {
            start: value("start").unwrap_or(0),
            whole: value("../size").map(|sectors| sectors * 512),
            is_built_in: false,
        });
    }
    let hardware = place.is_absolute() && !place.components().any(|c| c.as_os_str() == "virtual");
    Ok(Facts {
        start: 0,
        whole: None,
        is_built_in: hardware && value("removable") == Some(0),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn facts(_: &File) -> io::Result<Facts> {
    Ok(Facts::default())
}
