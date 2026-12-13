//! FN71b/FN71c: the kernel's PCI P2PDMA pool a card -- **one** reader, so the ledger, the console
//! and the NVMe-to-VRAM route can only disagree about a pool if this file does.
//!
//! A pool is billable and servable only when its provider **published** it (`p2pmem/published`
//! is `1`). That is not a Saber preference, it is what the interface means: `pci_p2pmem_publish()`
//! is what hands the reserved range to the p2pmem allocator, and therefore what makes
//! `p2pmem/allocate` readable and the pool's bytes real. The two other consumers already say so:
//! `tools/capture/p2p_mounts.sh` mounts `p2pmem/allocate` only when `published` is 1, and
//! [`crate::nvme::parse_pool_sysfs`] refuses a pool that is not published before opening it.
//!
//! **`size` alone does not mean "there is a pool".** A driver can register a `p2pmem` resource
//! and never publish it. AMD's out-of-tree ROCm `amdgpu` does exactly that: KFD's `kfd_ais_init`
//! calls `pci_p2pdma_add_resource(pdev, BAR 0, real_vram_size, 0)` for every large-BAR dGPU and
//! never calls `pci_p2pmem_publish`, so the sysfs advertises the WHOLE CARD as `size` with
//! `published` 0 and no pool exists. Reading `size` as a pool bills VRAM that no allocator gave
//! up: on a 32 GiB card the fence lost 32 GiB of a 32 GiB budget.
//!
//! The FN71 kernel patch (`amdgpu.p2pmem_mb=N`) does publish, so a patched boot keeps billing
//! exactly what it reserved. A tree without a `published` file at all (FN71's earlier shape, and
//! every synthetic sysfs the tests build) keeps the size-only answer.

use std::path::Path;

/// The sysfs root every PCI device lives under.
pub const SYSFS_PCI_DEVICES: &str = "/sys/bus/pci/devices";

/// The pool law, from the two files' contents: 0 unless the provider published a non-empty
/// range; the published range's bytes rounded UP to whole MiB (a fence never under-bills).
///
/// `published` is `None` when the file is absent. A `published` that is present but does not read
/// as a number is treated as published: the alternative is to under-bill a range the kernel may
/// have handed out.
#[must_use]
pub fn pool_from(size: &str, published: Option<&str>) -> u64 {
    if let Some(p) = published {
        if p.trim().parse::<u64>().ok() == Some(0) {
            return 0;
        }
    }
    size.trim()
        .parse::<u64>()
        .ok()
        .map_or(0, |b| b.div_ceil(1 << 20))
}

/// One device's pool in MiB (`<dir>/p2pmem/size`, `<dir>/p2pmem/published`; 0 = no pool).
fn one_mib(dir: &Path) -> u64 {
    let p2p = dir.join("p2pmem");
    let Ok(size) = std::fs::read_to_string(p2p.join("size")) else {
        return 0;
    };
    // an unreadable `published` is the older shape (the file did not exist): size alone
    let published = std::fs::read_to_string(p2p.join("published")).ok();
    pool_from(&size, published.as_deref())
}

/// `bdf`'s pool in MiB, or the box's largest when `bdf` is `None` (0 = no pool anywhere).
#[must_use]
pub fn pool_mib(root: &Path, bdf: Option<&str>) -> u64 {
    match bdf {
        Some(b) => one_mib(&root.join(b)),
        None => std::fs::read_dir(root)
            .map(|rd| rd.flatten().map(|e| one_mib(&e.path())).max().unwrap_or(0))
            .unwrap_or(0),
    }
}

/// This box's pool a card: [`pool_mib`] over [`SYSFS_PCI_DEVICES`] (the largest).
#[must_use]
pub fn box_pool_mib() -> u64 {
    pool_mib(Path::new(SYSFS_PCI_DEVICES), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pool_is_billed_only_when_its_provider_published_it() {
        // (size file, published file, MiB billed): the law's whole truth table over one device.
        // Sizes here are arbitrary on purpose -- the reader has no card in it.
        let cases: [(&str, Option<&str>, u64); 7] = [
            ("2147483648\n", Some("1\n"), 2_048),
            ("2147483648\n", Some("0\n"), 0),
            // FN71's earlier shape (no `published` file): size alone
            ("2147483648\n", None, 2_048),
            // a partial MiB rounds up; a zero-size published range is still no pool
            ("1048577\n", Some("1"), 2),
            ("0\n", Some("1\n"), 0),
            // an unreadable `published` is treated as published (never under-bill a fence)
            ("1048576\n", Some("x\n"), 1),
            // an unreadable `size` is no pool
            ("x\n", Some("1\n"), 0),
        ];
        for (size, published, want) in cases {
            assert_eq!(
                pool_from(size, published),
                want,
                "size {size:?} published {published:?}"
            );
        }
    }
}
