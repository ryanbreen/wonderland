"""What bu-sys declares of a system agrees with that system's C headers.

The declarations of C functions, the constants whose names the headers have too, and the records
marked `repr(C)` go into one C++ file of static assertions, which the compiler checks and nobody
runs. The test compares this machine's headers, on a Mac for both processors. For those of another system or processor, name it
and a clang++ command that finds its headers, as in

    python3 tests/bu_sys_headers_test.py freebsd-x86_64 clang++ --target=x86_64-unknown-freebsd15.2 \\
        -nostdinc++ --sysroot=/path/to/the/base/system

The names are macos-ARCH, linux-ARCH, freebsd-ARCH, and breenix-ARCH, with aarch64 or x86_64.
Linux needs the headers of musl, which our programs for it have inside, so a Linux with another C
library has to name them too. Breenix's are libs/libbreenix-libc/include of its repository.
"""

import collections
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SYS = ROOT / "userland/crates/bu-sys"
# What bu-sys is built for. The source is read with the conditions of each build, so the test sees
# code that this machine never compiles.
BUILDS = [(system, {"target_os": system, "target_arch": arch, "test": test,
                    "target_env": "musl" if system == "linux" else "",
                    "kani": test, "target_vendor": "apple" if system == "macos" else "unknown"})
          for system in ("macos", "linux", "freebsd", "breenix")
          for arch in ("aarch64", "x86_64") for test in (False, True)]
LITERAL = re.compile(r"""//[^\n]*|/\*.*?\*/|\bb?r(\#*)".*?"\1|"(?:\\.|[^"\\])*"
                         |'(?:\\(?:x..|u\{[^}]*\}|.)|[^'\\\n])'""", re.S | re.X)

HEADERS = {
    "all": """stddef.h sys/types.h sys/param.h unistd.h stdlib.h stdio.h string.h fcntl.h errno.h signal.h time.h
        utime.h poll.h dirent.h pwd.h grp.h netdb.h ifaddrs.h syslog.h termios.h spawn.h semaphore.h
        dlfcn.h utmpx.h sys/stat.h sys/statvfs.h sys/mman.h sys/ioctl.h sys/socket.h sys/resource.h
        sys/time.h sys/times.h sys/wait.h sys/file.h sys/uio.h sys/utsname.h sys/msg.h sys/sem.h
        sys/shm.h sys/ipc.h sys/select.h sys/un.h sys/mount.h net/if.h netinet/in.h netinet/ip.h
        netinet/tcp.h netinet/udp.h netinet/ip_icmp.h netinet/icmp6.h netinet/ip6.h arpa/inet.h
        sched.h pthread.h""",
    "macos": """util.h libproc.h crt_externs.h mach/mach.h mach/mach_time.h sys/sysctl.h sys/xattr.h
        sys/acl.h sys/disk.h sys/event.h sys/proc_info.h sys/clonefile.h sys/reboot.h net/if_dl.h
        net/if_types.h net/bpf.h net/route.h net/if_utun.h sys/kern_control.h sys/sys_domain.h
        sys/ttycom.h sys/random.h membership.h""",
    "linux": """pty.h utmp.h mntent.h crypt.h sys/statfs.h sys/syscall.h sys/sysinfo.h sys/xattr.h
        sys/prctl.h sys/ptrace.h sys/epoll.h sys/inotify.h sys/reboot.h sys/klog.h sys/timex.h
        sys/personality.h sys/swap.h sys/auxv.h sys/fsuid.h sys/sendfile.h sys/random.h linux/fs.h
        linux/loop.h linux/kd.h linux/vt.h linux/fb.h linux/blkpg.h linux/hdreg.h linux/if_tun.h
        linux/if_packet.h linux/if_ether.h linux/if_tunnel.h linux/netlink.h linux/rtnetlink.h
        linux/rtc.h linux/watchdog.h linux/nsfs.h linux/seccomp.h linux/filter.h linux/bpf.h
        linux/capability.h linux/landlock.h linux/fiemap.h linux/falloc.h linux/usbdevice_fs.h
        linux/sockios.h linux/errqueue.h linux/kcmp.h linux/input.h linux/reboot.h linux/blkzoned.h linux/sched.h linux/ioprio.h linux/openat2.h
        linux/memfd.h linux/random.h linux/neighbour.h linux/magic.h linux/mount.h linux/quota.h
        linux/sched/types.h linux/mman.h""",
    "freebsd": """libutil.h login_cap.h sys/elf_common.h sys/auxv.h sys/acl.h sys/extattr.h sys/sysctl.h sys/user.h
        sys/cpuset.h sys/procctl.h sys/reboot.h sys/disk.h sys/event.h sys/consio.h sys/kbio.h
        net/if_dl.h net/if_types.h net/if_tun.h net/bpf.h net/route.h dev/hid/hidraw.h
        sys/rtprio.h pthread_np.h sys/ttycom.h""",
    "breenix": "",
}

# Files whose numbers and records are Linux's on every system, because no request leaves the others.
LINUX_ONLY = {"netcfg/mod.rs", "mounting.rs", "namespace.rs", "privilege.rs", "console/mod.rs",
              "console/speaker.rs", "klog/mod.rs", "calls.rs", "storage.rs", "disk.rs", "loopdev.rs",
              "residency.rs", "sched.rs", "cgroup.rs", "tunnel.rs", "tracer.rs"}
# Constants whose name in the headers is another one, or none. The last two are addresses, which a
# static assertion refuses.
NAMES = dict(pair.split() for pair in """
    GET_SUPPORT WDIOC_GETSUPPORT, SET_INTERFACE TUNSETIFF, SET_PERSIST TUNSETPERSIST,
    SET_OWNER TUNSETOWNER, SET_GROUP TUNSETGROUP, DRIVE_COMMAND HDIO_DRIVE_CMD,
    CAPABILITY_VERSION_3 _LINUX_CAPABILITY_VERSION_3, EVENT_DEVICE EVIOCGSND(0), SETLKW F_SETLKW,
    WRLCK F_WRLCK, UNLCK F_UNLCK, NEWTIME CLONE_NEWTIME, NEWNS CLONE_NEWNS,
    NEWCGROUP CLONE_NEWCGROUP, NEWUTS CLONE_NEWUTS, NEWIPC CLONE_NEWIPC, NEWUSER CLONE_NEWUSER,
    NEWPID CLONE_NEWPID, NEWNET CLONE_NEWNET, MAGIC1 LINUX_REBOOT_MAGIC1,
    MAGIC2 LINUX_REBOOT_MAGIC2, CAD_ON LINUX_REBOOT_CMD_CAD_ON, SetReadOnly BLKROSET,
    ReadOnly BLKROGET, Reread BLKRRPART, Sectors BLKGETSIZE, Flush BLKFLSBUF, SetReadAhead BLKRASET,
    ReadAhead BLKRAGET, SetFileReadAhead BLKFRASET, FileReadAhead BLKFRAGET, MostSectors BLKSECTGET,
    Sector BLKSSZGET, LeastRequest BLKIOMIN, BestRequest BLKIOOPT, Misalignment BLKALIGNOFF,
    PhysicalSector BLKPBSZGET, DiscardZeroes BLKDISCARDZEROES, SetBlockSize BLKBSZSET,
    Zone BLKGETZONESZ, BlockSize BLKBSZGET, Size BLKGETSIZE64, Sequence BLKGETDISKSEQ
""".split(","))
# Its number on macOS is that of ENOTSUP, as its comment says.
NAMES["EOPNOTSUPP"] = "ENOTSUP"
NAMES.update(dict.fromkeys(["RESIZE_FS", "NCCS", "SIG_DFL", "SIG_IGN"]))
# Differences that were looked at. A result that is written `*const` here and `T *` there needs none.
KNOWN = {
    ("musl", "ioctl"): "declared with an int request; every request fits, and is passed as a register",
    ("macos", "sysctl"): "`newp` is only read: sysctl(3)",
    ("macos", "sysctlbyname"): "`newp` is only read: sysctl(3)",
    ("freebsd", "openpty"): "the modes and the size are only read: openpty(3)",
    ("musl", "msg_iovlen"): "an int, and four bytes that must be zero, as the upper half of ours is",
    ("musl", "msg_controllen"): "an int, and four bytes that must be zero, as the upper half of ours is",
    **{("musl", name): "newer than the headers of Linux 4.19 that musl's compiler may have"
       for name in ("loop_config", "cachestat", "sched_util_min", "sched_util_max", "open_how",
                    "mount_attr", "landlock_path_beneath_attr")},
    ("macos", "openpty"): "the modes and the size are only read: openpty(3)",
    ("", "if_dqblk"): "only for quotactl_fd of Linux",
    ("", "mmsghdr"): "only for recvmmsg of Linux; elsewhere it holds what recvmsg gave, one at a time",
}

# The C record of each `repr(C)` record, and its fields in the order of ours; `-` has none there.
# `<` marks a record that ends before the C one, and `>` one that goes on after it.
RECORDS = """
PollFd: pollfd fd events revents
EpollEvent: epoll_event events data
Flock Lock: flock kind=l_type whence=l_whence start=l_start len=l_len pid=l_pid system=l_sysid
Time: timespec sec=tv_sec nsec=tv_nsec
Attributes: termios input=c_iflag output=c_oflag control=c_cflag local=c_lflag line=c_line chars=c_cc
    ispeed=c_ispeed|__c_ispeed ospeed=c_ospeed|__c_ospeed
AttributeList: attrlist count=bitmapcount reserved common=commonattr volume=volattr directory=dirattr
    file=fileattr fork=forkattr
Winsize: winsize ws_row ws_col ws_xpixel ws_ypixel
NativeTime: timeval sec=tv_sec usec=tv_usec
Timeval: timeval tv_sec tv_usec
Request: ifreq name=ifr_name data=ifr_data rest=-
Timer: itimerval interval=it_interval value=it_value
Passwd: passwd name=pw_name password=pw_passwd uid=pw_uid gid=pw_gid change=pw_change class=pw_class
    gecos=pw_gecos home=pw_dir shell=pw_shell expire=pw_expire fields=pw_fields
Group: group name=gr_name password=gr_passwd gid=gr_gid members=gr_mem
Address: addrinfo flags=ai_flags family=ai_family kind=ai_socktype protocol=ai_protocol len=ai_addrlen
    canonical=ai_canonname socket=ai_addr next=ai_next
Interface: <ifaddrs next=ifa_next name=ifa_name flags=ifa_flags address=ifa_addr mask=ifa_netmask
    peer=ifa_dstaddr data=ifa_data
Vector: iovec base=iov_base len=iov_len
icmp6.rs/Header: msghdr name=msg_name name_len=msg_namelen vectors=msg_iov vectors_len=msg_iovlen
    control=msg_control control_len=msg_controllen flags=msg_flags
Many: mmsghdr header=msg_hdr size=msg_len
quota.rs/Block: if_dqblk hard_blocks=dqb_bhardlimit soft_blocks=dqb_bsoftlimit space=dqb_curspace
    hard_files=dqb_ihardlimit soft_files=dqb_isoftlimit files=dqb_curinodes block_time=dqb_btime
    file_time=dqb_itime valid=dqb_valid
freebsd/Mask(): cpuset_t 0=-
freebsd/Stat: >stat dev=st_dev ino=st_ino nlink=st_nlink mode=st_mode uid=st_uid gid=st_gid
    rdev=st_rdev accessed=st_atim modified=st_mtim changed=st_ctim birth=st_birthtim size=st_size
    blocks=st_blocks blksize=st_blksize tail=-
Process: kinfo_proc size=ki_structsize layout=ki_layout addresses=ki_args pid=ki_pid ppid=ki_ppid
    pgid=ki_pgid tpgid=ki_tpgid sid=ki_sid tsid=ki_tsid job_control=ki_jobc
    old_terminal=ki_tdev_freebsd11 signals=ki_siglist uid=ki_uid ruid=ki_ruid svuid=ki_svuid
    rgid=ki_rgid svgid=ki_svgid group_count=ki_ngroups groups=ki_groups virtual_bytes=ki_size
    resident=ki_rssize sizes=ki_swrss exit=ki_xstat estimates=ki_pctcpu runtime=ki_runtime
    start=ki_start children=ki_childtime flags=ki_flag trace=ki_traceflag state=ki_stat nice=ki_nice
    queue=ki_lock thread_name=ki_tdname wait_message=ki_wmesg login=ki_login lock_name=ki_lockname
    comm=ki_comm emulation=ki_emul login_class=ki_loginclass more_thread_name=ki_moretdname spare_text=ki_sparestrings
    spare_numbers=- terminal=ki_tdev processors=ki_oncpu others=- threads=ki_numthreads
    tid=ki_tid priority=ki_pri usage=ki_rusage child_usage=ki_rusage_ch kernel=ki_pcb
    spare_longs=ki_sparelongs thread_flags=ki_sflag
linux/Stat: stat dev=st_dev ino=st_ino nlink=st_nlink mode=st_mode uid=st_uid gid=st_gid rdev=st_rdev
    reserved=- size=st_size blksize=st_blksize blocks=st_blocks accessed=st_atim modified=st_mtim
    changed=st_ctim tail=-
macos/Stat: stat dev=st_dev mode=st_mode nlink=st_nlink ino=st_ino uid=st_uid gid=st_gid rdev=st_rdev
    accessed=st_atimespec modified=st_mtimespec changed=st_ctimespec birth=st_birthtimespec
    size=st_size blocks=st_blocks blksize=st_blksize tail=st_flags
linux/StatFs: statfs kind=f_type sizes_and_counts=f_bsize fsid=f_fsid tail=f_namelen
freebsd/StatFs: statfs version=f_version kind=f_type flags=f_flags frsize=f_bsize bsize=f_iosize
    blocks=f_blocks bfree=f_bfree bavail=f_bavail files=f_files ffree=f_ffree io_counts=f_syncwrites
    spare=- namemax=f_namemax owner=f_owner fsid=f_fsid reserved=- name=f_fstypename
    source=f_mntfromname target=f_mntonname
macos/StatFs: statfs sizes=f_bsize blocks=f_blocks bfree=f_bfree bavail=f_bavail files=f_files
    ffree=f_ffree fsid=f_fsid owner=f_owner kind=f_type flags=f_flags subtype=f_fssubtype
    name=f_fstypename target=f_mntonname source=f_mntfromname spare=-
linux/Vfs: statvfs bsize=f_bsize frsize=f_frsize blocks=f_blocks bfree=f_bfree bavail=f_bavail
    files=f_files ffree=f_ffree favail=f_favail fsid=f_fsid flags=f_flag namemax=f_namemax spare=-
macos/Vfs: statvfs bsize=f_bsize frsize=f_frsize counts=f_blocks fsid=f_fsid flags=f_flag
    namemax=f_namemax
macos/Action: sigaction handler=__sigaction_u mask=sa_mask flags=sa_flags
Action: sigaction handler=sa_handler flags=sa_flags mask=sa_mask restorer=sa_restorer
Set(): sigset_t 0=-
Event: kevent ident filter flags fflags data udata
shell.rs/Time: timeval sec=tv_sec usec=tv_usec
shell.rs/Record: rusage times=ru_utime rest=ru_maxrss reserved=-
os/posix/usage.rs/Record: rusage usage=ru_utime reserved=-
Usage: <rusage user=ru_utime system=ru_stime maxrss=ru_maxrss ixrss=ru_ixrss idrss=ru_idrss
    isrss=ru_isrss minflt=ru_minflt majflt=ru_majflt nswap=ru_nswap inblock=ru_inblock
    oublock=ru_oublock msgsnd=ru_msgsnd msgrcv=ru_msgrcv nsignals=ru_nsignals nvcsw=ru_nvcsw
    nivcsw=ru_nivcsw
shell.rs/Record(): >posix_spawnattr_t 0=-
utmpx.rs/Record: lastlogx seconds=ll_tv.tv_sec micros=ll_tv.tv_usec padding=- line=ll_line host=ll_host
macos/Entry: <utmpx user=ut_user id=ut_id line=ut_line pid=ut_pid kind=ut_type seconds=ut_tv.tv_sec
    micros=ut_tv.tv_usec padding=- host=ut_host
freebsd/Entry: <utmpx kind=ut_type seconds=ut_tv.tv_sec micros=ut_tv.tv_usec
    id=ut_id pid=ut_pid user=ut_user line=ut_line
    host=ut_host spare=__ut_spare
freebsd/Range: spacectl_range start=r_offset len=r_len
freebsd/Description: hidraw_gen_descriptor data=hgd_data language=hgd_lang_id most=hgd_maxlen size=hgd_actlen
    offset=hgd_offset config=hgd_config_index string=hgd_string_index interface=hgd_iface_index
    setting=hgd_altif_index endpoint=hgd_endpt_index kind=hgd_report_type reserved
cgroup.rs/Instruction: bpf_insn code registers=- offset=off value=imm
privilege.rs/Instruction: sock_filter code jump_true=jt jump_false=jf value=k
privilege.rs/Program: sock_fprog len filter
Instruction: sock_filter code jt jf k
macos/Instruction: bpf_insn code jt jf k
freebsd/Instruction: bpf_insn code jt jf k
capture/tap.rs/Program: sock_fprog count=len place=filter
capture/bpf.rs/Program: bpf_program count=bf_len place=bf_insns
Load: <bpf_attr kind=prog_type count=insn_cnt instructions=insns license=license log_level=log_level
    log_size=log_size log=log_buf
SchedAttr: >sched_attr size=size policy=sched_policy flags=sched_flags nice=sched_nice
    priority=sched_priority runtime=sched_runtime deadline=sched_deadline period=sched_period
    util_min=sched_util_min util_max=sched_util_max
privilege.rs/Header: __user_cap_header_struct version pid
Fsxattr: fsxattr xflags=fsx_xflags extsize=fsx_extsize nextents=fsx_nextents projid=fsx_projid
    cowextsize=fsx_cowextsize pad=fsx_pad
FiemapHeader: fiemap start=fm_start length=fm_length flags=fm_flags mapped=fm_mapped_extents
    count=fm_extent_count reserved=fm_reserved
FiemapExtent: fiemap_extent logical=fe_logical physical=fe_physical length=fe_length reserved=-
    reserved64=- flags=fe_flags reserved32=-
Fiemap: >fiemap header=- extents=fm_extents
FstrimRange: fstrim_range start len minlen
BlkpgArg: blkpg_ioctl_arg op flags datalen data
BlkpgPartition: blkpg_partition start length pno devname volname
loopdev.rs/Record: loop_info64 device=lo_device inode=lo_inode rdevice=lo_rdevice offset=lo_offset
    size_limit=lo_sizelimit number=lo_number encrypt_type=lo_encrypt_type
    encrypt_key_size=lo_encrypt_key_size flags=lo_flags file_name=lo_file_name
    crypt_name=lo_crypt_name encrypt_key=lo_encrypt_key init=lo_init
Config: loop_config fd block_size info reserved=__reserved
CachedPages: cachestat resident=nr_cache dirty=nr_dirty writeback=nr_writeback evicted=nr_evicted
    recently_evicted=nr_recently_evicted
Transfer: usbdevfs_ctrltransfer request_type=bRequestType request=bRequest value=wValue index=wIndex
    length=wLength timeout=timeout data=data
BsdInfo: proc_bsdinfo flags=pbi_flags status=pbi_status xstatus=pbi_xstatus pid=pbi_pid ppid=pbi_ppid
    uid=pbi_uid gid=pbi_gid ruid=pbi_ruid rgid=pbi_rgid svuid=pbi_svuid svgid=pbi_svgid rfu=rfu_1
    comm=pbi_comm name=pbi_name nfiles=pbi_nfiles pgid=pbi_pgid pjobc=pbi_pjobc tdev=e_tdev
    tpgid=e_tpgid nice=pbi_nice start_sec=pbi_start_tvsec start_usec=pbi_start_tvusec
TaskInfo: proc_taskinfo virtual_size=pti_virtual_size resident_size=pti_resident_size
    total_user=pti_total_user total_system=pti_total_system threads_user=pti_threads_user
    threads_system=pti_threads_system policy=pti_policy faults=pti_faults pageins=pti_pageins
    cow_faults=pti_cow_faults messages_sent=pti_messages_sent messages_received=pti_messages_received
    syscalls_mach=pti_syscalls_mach syscalls_unix=pti_syscalls_unix csw=pti_csw
    threadnum=pti_threadnum numrunning=pti_numrunning priority=pti_priority
TaskAllInfo: proc_taskallinfo bsd=pbsd task=ptinfo
ThreadInfo: proc_threadinfo user_time=pth_user_time system_time=pth_system_time
    cpu_usage=pth_cpu_usage policy=pth_policy run_state=pth_run_state flags=pth_flags
    sleep_time=pth_sleep_time current_priority=pth_curpri priority=pth_priority
    max_priority=pth_maxpriority name=pth_name
VinfoStat: vinfo_stat dev=vst_dev mode=vst_mode nlink=vst_nlink ino=vst_ino uid=vst_uid gid=vst_gid
    times=vst_atime size=vst_size blocks=vst_blocks blksize=vst_blksize flags=vst_flags
    generation=vst_gen rdev=vst_rdev spare=vst_qspare
VnodeInfo: vnode_info stat=vi_stat kind=vi_type pad=vi_pad fsid=vi_fsid
VnodeInfoPath: vnode_info_path info=vip_vi path=vip_path
VnodePathInfo: proc_vnodepathinfo cwd=pvi_cdir root=pvi_rdir
RegionInfo: proc_regioninfo protection=pri_protection max_protection=pri_max_protection
    inheritance=pri_inheritance flags=pri_flags offset=pri_offset behavior=pri_behavior
    user_wired_count=pri_user_wired_count user_tag=pri_user_tag pages_resident=pri_pages_resident
    pages_shared_now_private=pri_pages_shared_now_private pages_swapped_out=pri_pages_swapped_out
    pages_dirtied=pri_pages_dirtied ref_count=pri_ref_count shadow_depth=pri_shadow_depth
    share_mode=pri_share_mode private_pages_resident=pri_private_pages_resident
    shared_pages_resident=pri_shared_pages_resident obj_id=pri_obj_id depth=pri_depth
    address=pri_address size=pri_size
RegionWithPath: proc_regionwithpathinfo region=prp_prinfo vnode=prp_vip
FdInfo: proc_fdinfo fd=proc_fd kind=proc_fdtype
FileInfo: proc_fileinfo open_flags=fi_openflags status=fi_status offset=fi_offset kind=fi_type
    guard_flags=fi_guardflags
VnodeFdInfo: vnode_fdinfowithpath file=pfi vnode=pvip
HandleFdInfo: >socket_fdinfo file=pfi stat=psi handle=- rest=-
Statistics: <vm_statistics64 free=free_count active=active_count inactive=inactive_count
    wired=wire_count events=zero_fill_count purgeable=purgeable_count speculative=speculative_count
    transfers=decompressions compressor=compressor_page_count throttled=throttled_count
    external=external_page_count internal=internal_page_count
    uncompressed=total_uncompressed_pages_in_compressor
"""

SIZES = """
all: rlimit 16, itimerval 32, timespec 16
linux: rtc_time 36, rtc_wkalrm 40, timex 208, watchdog_info 40, statx 256, sockaddr_ll 20, ifreq 40,
    ifconf 16, __user_cap_data_struct 12, utsname 390, sock_filter 8, sock_fprog 16, open_how 24,
    mount_attr 32, landlock_path_beneath_attr 12, usbdevfs_ctrltransfer 24, vt_stat 6, kbentry 4,
    statfs 120, statvfs 112, siginfo_t 128, sigset_t 128
macos: utsname 1280, statvfs 64, statfs 2168, timeval 16, siginfo_t 104, sigset_t 4
freebsd: utsname 1280, statfs 2344, stat 224, kinfo_proc 1088, siginfo_t 80, sigset_t 16
"""

TYPES = {"i8": "signed char", "u8": "unsigned char", "bool": "bool", "i16": "short",
         "u16": "unsigned short", "i32": "int", "u32": "unsigned", "i64": "long", "u64": "unsigned long",
         "isize": "long", "usize": "unsigned long", "f64": "double", "f32": "float", "c_char": "char",
         "c_int": "int", "c_uint": "unsigned", "c_long": "long", "c_ulong": "unsigned long",
         "c_void": "void"}

# A constant, also one inside of a macro that writes the `const`.
CONSTANT = r"\b([A-Z][A-Z0-9_]*)\s*:\s*[\w:<>\[\] ;*]+?=\s*([^;=]+);"

# `same<R, A...>(f)`: f has as many arguments as A, each of the same size and kind. Where ours is an
# address that is written, the header may say that it is only read, and never the other way round.
START = """
template<class T> constexpr char kind = 'i';
template<class T> constexpr char kind<T*> = 'w';
template<class T> constexpr char kind<const T*> = 'r';
template<> constexpr char kind<double> = 'd';
template<> constexpr char kind<float> = 'd';
template<class T, unsigned long N> using many = T[N];
template<class T> constexpr bool address = kind<T> == 'w' || kind<T> == 'r';
template<class T> constexpr int size = sizeof(T);
template<> constexpr int size<void> = 0;
template<class O, class T> constexpr bool fits = sizeof(O) == sizeof(T)
    && (kind<O> == kind<T> || kind<O> == 'w' && kind<T> == 'r');
template<class O, class T> constexpr bool gives = size<O> == size<T>
    && (kind<O> == kind<T> || address<O> && address<T>);
template<class... O> struct list {
    template<class... T> static constexpr bool fit() {
        if constexpr (sizeof...(O) == sizeof...(T)) return (fits<O, T> && ...); else return false;
    }
};
template<class R, class... O, class r, class... a> constexpr bool same(r (*)(a...)) {
    return gives<R, r> && list<O...>::template fit<a...>();
}
template<class R, class... O, class r, class... a> constexpr bool more(r (*)(a..., ...)) {
    return gives<R, r> && list<O...>::template fit<a...>();
}
"""


def holds(condition, build):
    """Whether a cfg condition holds in a build."""
    name, _, inside = condition.strip().partition("(")
    if inside:
        parts, depth = [""], 0
        for c in inside[:inside.rindex(")")]:
            depth += (c == "(") - (c == ")")
            if c == "," and not depth:
                parts.append("")
            else:
                parts[-1] += c
        found = [holds(part, build) for part in parts if part.strip()]
        return {"all": all, "any": any, "not": lambda one: not one[0]}[name](found)
    key, _, value = (part.strip(' "') for part in condition.partition("="))
    if key == "target_feature":  # Rust links musl in.
        return value in ("sse2", "neon") or value == "crt-static" and build["target_env"] == "musl"
    return build["test"] if key == "feature" else build.get(key, False) == (value or True)


def closing(code, at):
    """The place after the bracket that closes the one at `at`."""
    depth = 0
    for at in range(at, len(code)):
        depth += (code[at] in "([{") - (code[at] in ")]}")
        if not depth:
            break
    return at + 1


def extent(code, at):
    """Where the item, statement, or argument ends that starts at `at`."""
    word = re.compile(r"\s*(?:pub\b(?:\([^)]*\))?\s*)?((?:const\s+(?=fn|unsafe))?\w*)").match(code, at)
    plain = word[1] in ("let", "static", "const", "use", "type")
    item = plain or re.match(r"const\s|(?:fn|unsafe|extern|impl|struct|enum|mod|trait)$", word[1])
    while at < len(code):
        c = code[at]
        if c in "([{":
            at = closing(code, at)
            if c == "{" and not plain and not re.compile(r"\s*(?:else\b|[.?])").match(code, at):
                return at
            continue
        if c in ")]}":
            return at
        at += 1
        if c == ";" or c == "," and not item:
            return at
    return at


def conditions(text, code):
    """Each cfg condition, or cfg_attr's, with the part of the file that it governs."""
    for found in re.finditer(r"#(!?)\[(cfg|cfg_attr|test)\b\(?", code):
        end = closing(code, found.end() - 1) if found[2] != "test" else found.end()
        condition = text[found.end():end - 1] if found[2] != "test" else "test"
        start = code.index("]", end) + 1 if found[2] == "test" else end + 1
        while more := re.compile(r"\s*#\[").match(code, start):
            start = closing(code, more.end() - 1)
        if found[2] == "cfg_attr":
            first = closing(condition, condition.index("(")) if re.match(r"\s*\w+\(", condition) \
                else condition.index(",")
            yield condition[:first], (found.start(), end)
        else:
            yield condition, (0, len(code)) if found[1] else (found.start(), extent(code, start))


def sources():
    """Each source file of bu-sys: its text, the text without comments and strings, its conditions
    as (condition, area), and the ways that lead to it, each a list of conditions."""
    files = {}
    todo = [(SYS / "src/lib.rs", SYS / "src", [])]
    todo += [(path, path.parent, ["test"]) for path in sorted(SYS.glob("tests/*.rs"))]
    while todo:
        path, folder, way = todo.pop()
        if path not in files:
            text = path.read_text(encoding="utf-8")
            code = LITERAL.sub(lambda m: re.sub(r"[^\n]", " ", m[0]), text)
            files[path] = (text, code, list(conditions(text, code)), [])
        text, code, areas, ways = files[path]
        ways.append(way)
        for found in re.finditer(r"include!\(", code):
            here = way + [c for c, (a, b) in areas if a <= found.start() < b]
            name = re.compile(r'"([^"]+)"').match(text, found.end())[1]
            todo.append((path.parent / name, folder, here))
        for found in re.finditer(r"((?:#\[[^\]]*\]\s*)*)(?:pub\b(?:\([^)]*\))?\s*)?\bmod (\w+);", code):
            at = found.start(2)
            here = way + [c for c, (a, b) in areas if a <= at < b]
            named = re.findall(r'(?:cfg_attr\((.*), )?path = "([^"]+)"', text[found.start():at])
            for condition, name in named:
                child = path.parent / name
                todo.append((child, child.parent, here + ([condition] if condition else [])))
            if all(condition for condition, _ in named):
                below = folder / found[2]
                child = below.with_suffix(".rs")
                child = child if child.exists() else below / "mod.rs"
                if child.exists():
                    todo.append((child, below, here + [f"not({c})" for c, _ in named]))
    return files


def compiled(file, at, build):
    """Whether a build has what is at a place in a file."""
    here = [c for c, (a, b) in file[2] if a <= at < b]
    return any(all(holds(c, build) for c in way + here) for way in file[3])


def table():
    """The rows of RECORDS: {name: (mark, C type, {field: names in the headers})}."""
    out = {}
    for row in re.sub(r"\n +", " ", RECORDS.strip()).splitlines():
        names, _, rest = row.partition(": ")
        kind, *fields = rest.split()
        pairs = [field.partition("=")[::2] for field in fields]
        for name in names.split():
            out[name] = kind, {ours: (theirs or ours).split("|") for ours, theirs in pairs}
    return out


def native(kind):
    """A C type by its name in the tables."""
    return kind if kind.endswith("_t") else ("union " if kind == "bpf_attr" else "struct ") + kind


def split(inside):
    """The parts of a list and the place of each, at the commas outside of any bracket."""
    depth, start, out = 0, 0, []
    for at, c in enumerate(inside + ","):
        depth += (c in "([{<") - (c in ")]}" or c == ">" and inside[at - 1] != "-")
        if c == "," and not depth:
            if inside[start:at].strip():
                out.append((start, inside[start:at]))
            start = at + 1
    return out


class Build:
    """The declarations of bu-sys in one build, as lines of C++, and what each line says."""

    def __init__(self, target):
        self.target = target
        self.system, _, self.arch = target.partition("-")
        self.build = next(b for s, b in BUILDS if s == self.system and b["test"]
                          and b["target_arch"] == self.arch)
        self.env = self.build["target_env"]
        self.files = sources()
        self.wrong = []
        self.lines, self.says, self.records, self.counts = [], {}, {}, collections.Counter()
        self.kinds = {}
        for path, found in self.items(r"\btype (\w+) = (\[[^\]]*\]|[^;]+);"):
            if found[2].split("::")[-1] != found[1]:
                self.kinds.setdefault(found[1], found[2])
                self.kinds[path, found[1]] = found[2]
        self.constants = {}
        self.symbols = {}
        for path, found in self.items(CONSTANT):
            self.constants.setdefault(found[1], found[2])
            self.constants[path, found[1]] = found[2]

    def items(self, pattern, flags=0):
        for path, file in self.files.items():
            for found in re.finditer(pattern, file[1], flags):
                if compiled(file, found.end() - 1, self.build):
                    yield path, found

    def where(self, path, at):
        return f"{path.relative_to(SYS)}:{self.files[path][1].count(chr(10), 0, at) + 1}"

    def claim(self, says, condition):
        self.lines.append(f"static_assert({condition});")
        self.says[len(self.lines)] = says

    def number(self, path, text):
        """A constant expression with the constants of its file, as a C one."""
        text = re.sub(r"Request::new\((\w+)\)", r"\1", re.sub(r"\bas [iu]\w+", "", text))
        text = re.sub(r"(?<=[0-9a-fA-F])_?[iu](?:8|16|32|64|size)\b|(?<=[0-9a-fA-F])_(?=[0-9a-fA-F])",
                      "", text)
        text = re.sub(r"0o([0-7]+)", r"0\1", text)
        for _ in range(4):
            text = re.sub(r"\b[A-Z]\w*\b", lambda m: "({})".format(
                self.constants.get((path, m[0]), self.constants.get(m[0], m[0]))), text)
        return " ".join(text.split())

    def kind(self, path, text):
        """The C++ type of a Rust one, or None."""
        text = " ".join(text.split())
        if text.startswith("*const"):
            return "const void*"
        if text.startswith(("*", "&", "Option<")) or re.match(r'(unsafe )?(extern *("C" *)?)?fn\b', text):
            return "void*"
        if text in ("!", "()"):
            return "void"
        if text.startswith("["):
            inside, _, length = text[1:-1].rpartition(";")
            one = self.kind(path, inside)
            return one and f"many<{one}, {self.number(path, length)}>"
        last = re.sub(r"<.*", "", text).split("::")[-1]
        if last in TYPES:
            return TYPES[last]
        if known := self.kinds.get((path, last)) or (path, last) not in self.records and self.kinds.get(last):
            return self.kind(path, known)
        found = {where: name for (where, ours), name in self.records.items() if ours == last}
        # Of several with one name, it is that of this file, or of the module that it takes it from.
        return found.get(path) or found.get(self.source(path, last)) or (found.popitem()[1] if len(found) == 1 else None)

    def source(self, path, name):
        """The file of the module that this one takes a name from."""
        used = re.search(rf"\buse crate::(\w+)::[^;]*\b{name}\b", self.files[path][1])
        return used and SYS / f"src/{used[1]}.rs"

    def functions(self):
        for path, block in self.items(r"\bextern\s+\{"):
            text, code = self.files[path][:2]
            end = closing(code, block.end() - 1)
            for found in re.compile(r"\bfn (\w+)\s*\(").finditer(code, block.end(), end):
                if not compiled(self.files[path], found.start(), self.build):
                    continue
                before = text[max(code.rfind(";", 0, found.start()) + 1, block.end()):found.start()]
                links = re.findall(r'(?:cfg_attr\((.*?),\s*)?link_name = "([\w$]+)', before, re.S)
                symbol = ([link for condition, link in links
                           if not condition or holds(condition, self.build)] or [found[1]])[0]
                name = symbol.partition("$")[0]
                close = closing(code, found.end() - 1)
                result = re.compile(r"\s*(?:->([^;]+))?;").match(code, close)[1] or "()"
                parts = [part.partition(":")[2] or part.strip()
                         for at, part in split(code[found.end():close - 1])
                         if compiled(self.files[path], found.end() + at + len(part) - 1, self.build)]
                kinds = [self.kind(path, part) for part in [result] + parts if part != "..."]
                self.counts["functions"] += 1
                if {(self.env, name), (self.system, name)} & set(KNOWN):
                    continue
                says = f"{self.where(path, found.start())}: {name}"
                if None in kinds:
                    self.wrong.append(f"{says} has a type that this test does not know")
                    continue
                self.claim(says, f"{'more' if '...' in parts else 'same'}<{', '.join(kinds)}>(&::{name})")
                # A header can give a function another symbol. On a Mac with an x86-64 processor,
                # statfs is statfs$INODE64, and plain statfs fills an older record.
                self.lines.append(f'extern "C" {{ extern void* const symbol{len(self.lines)}; '
                                  f"void* const symbol{len(self.lines)} = (void*)&::{name}; }}")
                self.symbols[f"symbol{len(self.lines) - 1}"] = (says, symbol)

    def numbers(self):
        variants = [found for found in self.items(r"\b([A-Z][a-z]\w*) = (0x\w+),") if found[1][1] in NAMES]
        for path, found in [*self.items(CONSTANT), *variants]:
            inside = str(path.relative_to(SYS / "src")) if SYS / "src" in path.parents else ""
            name = NAMES.get(found[1], found[1])
            if not name or self.system in ("macos", "freebsd") and inside in LINUX_ONLY:
                continue
            value = self.number(path, found[2])
            if re.search(r"[A-Za-z_\[]", re.sub(r"\b0x[0-9a-fA-F]+\b", "", value)):
                continue
            module = re.findall(r"\bmod (\w+) \{", self.files[path][1][:found.start()])[-1:]
            names = [name] + ([f"SYS_{name.removeprefix('SYS_').lower()}"] if module and module[0] in
                              ("number", "shared", "numbers", "nr") or name.startswith("SYS_") else [])
            for one in names + ([f"SYS_{name.lower()}"] if name in ("STATX", "BPF") else []):
                self.lines += [f"#ifdef {one.partition('(')[0]}", f'#pragma message("seen {one}")']
                self.claim(f"{self.where(path, found.start())}: {found[1]} is {value}",
                           f"(unsigned)({one}) == (unsigned)({value})")
                self.lines.append("#endif")

    def body(self, path, found):
        code = self.files[path][1]
        return code[found.end():closing(code, found.end() - 1) - 1]

    def layouts(self):
        rows = table()
        pattern = r"#\[repr\(C\b(?:, align\((\d+)\))?\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub\b(?:\([^)]*\))?\s*)?struct (\w+)(?:<\w+ = ([^>]*)>)?\s*([{(])"
        todo = [(found[2], path, found) for path, found in self.items(pattern)]
        while todo:
            # A record comes after those that it holds.
            _, path, found = todo.pop(next((n for n, (_, path, found) in enumerate(todo) if not any(
                re.search(rf"\b{name}\b", self.body(path, found)) for name, where, one in todo
                if where in (path, SYS / "src/types.rs", self.source(path, name)) and one is not found)), 0))
            code, plain = self.files[path][1], found[4] == "("
            inside = self.body(path, found)
            fields = []
            for at, part in split(inside):
                if compiled(self.files[path], found.end() + at + len(part) - 1, self.build):
                    part = re.sub(r"#\[[^\]]*\]|\bpub\b(?:\([^)]*\))?", "", part).strip()
                    fields.append((f"f{len(fields)}", part) if plain else part.split(":", 1))
            if found[3]:
                self.kinds[path, "T"] = found[3]
            kinds = [self.kind(path, kind) for _, kind in fields]
            says = f"{self.where(path, found.start())}: {found[2]}"
            if None in kinds:
                self.wrong.append(f"{says} has a type that this test does not know")
                continue
            ours = f"ours{len(self.lines)}"
            self.lines.append(f"struct {f'alignas({found[1]}) ' if found[1] else ''}{ours} {{ "
                              + " ".join(f"{kind} {name.strip()}_;" for kind, (name, _) in zip(kinds, fields)) + " };")
            self.records[path, found[2]] = ours
            if SYS / "src" not in path.parents:
                continue
            name = str(path.relative_to(SYS / "src"))
            if self.system in ("macos", "freebsd") and name in LINUX_ONLY:
                continue
            title = found[2] + "()" * plain
            row = next((rows[key] for key in (f"{name}/{title}", f"{self.system}/{title}", title)
                        if key in rows), None)
            if row is None:
                self.wrong.append(f"{says} is not in RECORDS")
                continue
            mark, theirs = row[0][0], native(row[0].lstrip("<>"))
            if (self.env, row[0]) in KNOWN:
                continue
            self.counts["records"] += 1
            self.claim(f"{says}: its size", f"sizeof({ours}) {'<=' if mark == '<' else '>=' if mark == '>' else '=='} sizeof({theirs})")
            for kind, (field, _) in zip(kinds, fields):
                field = field.strip()
                names = row[1].get(field if not plain else "0")
                if names is None:
                    self.wrong.append(f"{says}: RECORDS lacks {field}")
                    continue
                for one in names if names != ["-"] and (self.env, names[0]) not in KNOWN else []:
                    test = f"offsetof({ours}, {field}_) == offsetof(T, {one})"
                    if kind in TYPES.values() or kind.endswith("*"):
                        test += f" && sizeof({ours}::{field}_) == sizeof(((T*)nullptr)->{one})"
                    if len(names) == 1:
                        self.claim(f"{says}.{field} is {one}", re.sub(r"\bT\b", theirs, test))
                    elif one != "-":
                        self.claim(f"{says}.{field} is one of {names}", "[]<class T>(T*) { if constexpr "
                                   f"(requires {{ &T::{one}; }}) return {test}; else return true; }}"
                                   f"(({theirs}*)nullptr)")
        for row in re.sub(r"\n +", " ", SIZES.strip()).splitlines():
            system, _, rest = row.partition(": ")
            for kind, size in (one.split() for one in rest.split(", ")) if system in ("all", self.system) else ():
                if (self.env, kind) in KNOWN:
                    continue
                self.counts["sizes"] += 1
                self.claim(f"the size of {kind} is {size}", f"sizeof({native(kind)}) == {size}")

    def text(self):
        """The whole C++ file."""
        self.lines = ["#define _GNU_SOURCE 1"] if self.system == "linux" else []
        for header in (HEADERS["all"] + " " + HEADERS[self.system]).split():
            # Two headers of Linux define again what the C library has.
            if header.startswith("linux/"):
                self.lines += ["#define iphdr linux_iphdr", "#define sched_param linux_sched_param"]
            self.lines += [f"#if __has_include(<{header}>)", f"#include <{header}>", "#endif", "#undef iphdr", "#undef sched_param"]
        self.lines += START.strip().splitlines()
        self.layouts()
        self.functions()
        self.numbers()
        return "\n".join(self.lines) + "\n"


def compare(target, compiler):
    """The differences between bu-sys and the headers that the compiler finds, and how much of it
    was compared."""
    build = Build(target)
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder, "claims.cpp")
        file.write_text(build.text(), encoding="utf-8")
        result = subprocess.run([*compiler, "-std=c++20", "-S", "-o", file.with_suffix(".s"), "-ferror-limit=0", "-Wno-everything",
                                 "-W#pragma-messages", "-fno-caret-diagnostics", "-fno-spell-checking", file],
                                capture_output=True, text=True)
        made = file.with_suffix(".s").read_text(encoding="utf-8") if result.returncode == 0 else ""
    wrong = build.wrong
    named = dict(re.findall(r'^"?_?(symbol\d+)"?:.*\n\s*\.(?:quad|xword)\s+"?_?([\w$]+)', made, re.M))
    if made and named.keys() != build.symbols.keys():
        wrong.append("the compiler's output lacks symbols that this test asked for")
    # The other suffixes, such as $DARWIN_EXTSN, choose what a function does, and not its records.
    wrong += [f"{says} is {named[one]} in the header" for one, (says, symbol) in build.symbols.items()
              if ("$INODE64" in named.get(one, symbol)) != ("$INODE64" in symbol)]
    for line in result.stderr.splitlines():
        found = re.match(r"(.*?):(\d+):\d+: (?:fatal )?error: (.*)", line)
        # Breenix has headers for a part only, and what they lack is not compared.
        if found and not (build.system == "breenix"
                          and re.search("incomplete type|no member named", found[3])):
            ours = found[1] == str(file) and build.says.get(int(found[2]))
            wrong.append(f"{ours or line}" + (f" ({found[3]})" if ours else ""))
    build.counts["constants"] = result.stderr.count(": warning: seen ")
    return sorted(set(wrong)), build.counts


class Headers(unittest.TestCase):
    def test_bu_sys_agrees_with_the_headers_of_this_system(self):
        system = {"Darwin": "macos", "Linux": "linux", "FreeBSD": "freebsd"}.get(platform.system())
        if system is None or shutil.which("clang++") is None:
            self.skipTest("this needs clang++ and a system that bu-sys names")
        if system == "linux" and platform.libc_ver()[0]:
            self.skipTest("this needs the headers of musl")
        arch = "x86_64" if platform.machine() in ("x86_64", "amd64") else "aarch64"
        # The driver of Linux finds C's headers without those of C++, which are not always there.
        compiler = ["clang++", *(["-nostdinc++"] if system == "linux" else [])]
        targets = {f"{system}-{arch}": compiler}
        if system == "macos":
            targets = {f"macos-{ours}": [*compiler, "-arch", theirs]
                       for ours, theirs in (("aarch64", "arm64"), ("x86_64", "x86_64"))}
        for target, compiler in targets.items():
            with self.subTest(target):
                wrong, counts = compare(target, compiler)
                self.assertEqual(wrong, [])
                # Without these, a scanner that finds nothing would pass.
                for what, least in (("functions", 100), ("constants", 100), ("records", 10)):
                    self.assertGreater(counts[what], least, what)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        unittest.main()
    wrong, counts = compare(sys.argv[1], sys.argv[2:])
    print(f"{sys.argv[1]}: " + ", ".join(f"{number} {what}" for what, number in counts.items()))
    sys.exit("\n".join(wrong) or 0)
