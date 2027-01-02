//! A device that is only a journal, for filesystems on other devices: the superblock, and
//! that of the journal in the block after it. Both are as Debian 13's mke2fs writes them.
use super::*;

/// The fewest blocks that a journal can have.
const LEAST: usize = 1024;

impl<'a> Format<'a> {
    /// Lay out the device. Of all features, it has only the checksum of its superblock.
    pub(super) fn device(mut self) -> Result<Plan<'a>> {
        if self.blocks < LEAST {
            return Err(Error::other("Journal must be at least 1024 blocks"));
        }
        self.compat = 0;
        self.incompat = JOURNAL_DEVICE;
        self.restrict &= METADATA_SUMS;
        (self.cluster, self.apart) = (1, None);
        let sums = self.sums();
        let mut space = Space::new(self.blocks, 1);
        space.mark(0, self.blocks);
        Ok(Plan {
            first: self.first(),
            per: 8 * self.size,
            groups: 0,
            ipg: 0,
            table: 0,
            desc: 32,
            gdt: 0,
            spare: 0,
            reserved: 0,
            space,
            tables: Vec::new(),
            inodes: Vec::new(),
            contents: Vec::new(),
            copied: files::Copied::default(),
            journal: Vec::new(),
            quotas: Default::default(),
            sign: 0,
            last_inode: 0,
            overhead: 0,
            written: match (sums, self.size) {
                (false, _) => 0,
                (true, 1024) => 5,
                (true, _) => 4,
            },
            small: false,
            crowded: false,
            opt: self,
        })
    }
}
impl Plan<'_> {
    /// Whether this is only a journal.
    pub fn is_journal(&self) -> bool {
        self.opt.incompat & JOURNAL_DEVICE != 0
    }
    /// Write it, with zeros in all blocks of the journal, so that no change of an older one
    /// can be taken for one of a new filesystem.
    pub(super) fn device_steps(&self, medium: Medium, take: &mut Take<'_>) -> Result<()> {
        let size = self.opt.size;
        if medium == Medium::Used {
            take(Step::Zero(0, self.opt.blocks * size))?;
        }
        let mut head = vec![0; size];
        let numbers = [
            0xc03b_3998,
            4,
            0,
            size,
            self.opt.blocks,
            // The blocks before that are the two superblocks, and the one in front of them.
            self.first + 2,
            1,
            0,
        ];
        for (i, number) in numbers.into_iter().enumerate() {
            head[i * 4..i * 4 + 4].copy_from_slice(&(number as u32).to_be_bytes());
        }
        head[0x30..0x40].copy_from_slice(&self.opt.uuid.0);
        take(Step::Write((self.first + 1) * size, &head))?;
        take(Step::Settle)?;
        let mut sb = self.superblock();
        // Nothing here is a directory, whose hashes this is about.
        put32(&mut sb, 0x160, 0);
        if self.opt.sums() {
            let sum = crc32c(u32::MAX, &sb[..1020]);
            put32(&mut sb, 1020, sum as usize);
        }
        take(Step::Write(1024, &sb))?;
        take(Step::Settle)
    }
}
