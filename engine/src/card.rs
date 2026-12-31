//! The host's end of a machine's network card, held by hand: what the machine
//! sends is read as it leaves, and what is written arrives as if the network
//! had brought it.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

use anyhow::Context;

const ALL: u16 = 0x0003; // ETH_P_ALL
const IGNORE_OUTGOING: libc::c_int = 23;
const QDISC_BYPASS: libc::c_int = 20;
const STATISTICS: libc::c_int = 6;
/// The most a machine's card hands over at once, with room for its header.
pub const LARGEST: usize = 65536 + 64;

pub struct Card {
    socket: OwnedFd,
}

fn option<T>(socket: &OwnedFd, level: libc::c_int, name: libc::c_int, value: &T) -> std::io::Result<()> {
    // SAFETY: the kernel reads `size_of::<T>()` bytes from a value that outlives the call.
    let failed = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            level,
            name,
            std::ptr::from_ref(value).cast(),
            size_of::<T>() as libc::socklen_t,
        )
    };
    if failed != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

impl Card {
    pub fn open(name: &str) -> anyhow::Result<Self> {
        let plain = std::ffi::CString::new(name)?;
        // SAFETY: a C string of ours, only read.
        let index = unsafe { libc::if_nametoindex(plain.as_ptr()) };
        if index == 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("there is no card {name}"));
        }
        // SAFETY: no memory is named; a descriptor that is not negative is ours alone.
        // No protocol yet, or packets of every other card would come until it is bound.
        let socket = unsafe {
            let fd = libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0);
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).context("raw packets need root");
            }
            OwnedFd::from_raw_fd(fd)
        };
        option(&socket, libc::SOL_PACKET, IGNORE_OUTGOING, &1i32).context("PACKET_IGNORE_OUTGOING")?;
        option(&socket, libc::SOL_PACKET, QDISC_BYPASS, &1i32).context("PACKET_QDISC_BYPASS")?;
        option(&socket, libc::SOL_SOCKET, libc::SO_RCVBUFFORCE, &(32i32 << 20)).context("SO_RCVBUFFORCE")?;
        // SAFETY: a sockaddr_ll of zeroes is valid; it outlives the call, which reads its size.
        let failed = unsafe {
            let mut at: libc::sockaddr_ll = std::mem::zeroed();
            at.sll_family = libc::AF_PACKET as u16;
            at.sll_protocol = ALL.to_be();
            at.sll_ifindex = index as i32;
            libc::bind(socket.as_raw_fd(), (&raw const at).cast(), size_of::<libc::sockaddr_ll>() as libc::socklen_t)
        };
        if failed != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("the card {name} cannot be listened on"));
        }
        Ok(Self { socket })
    }

    /// Puts a frame on the machine's card. Whether it was taken: a full card loses it, as a network does.
    pub fn send(&self, frame: &[u8]) -> bool {
        // SAFETY: reads the frame's bytes only.
        let sent = unsafe { libc::send(self.socket.as_raw_fd(), frame.as_ptr().cast(), frame.len(), 0) };
        sent == frame.len() as isize
    }

    /// The next frame the machine sent, if there is one.
    pub fn take<'a>(&self, into: &'a mut [u8]) -> Option<&'a [u8]> {
        // SAFETY: writes at most `into.len()` bytes into a buffer of ours.
        let came = unsafe { libc::recv(self.socket.as_raw_fd(), into.as_mut_ptr().cast(), into.len(), 0) };
        (came > 0).then(|| &into[..came as usize])
    }

    /// How many frames were lost for want of room since this was last asked.
    pub fn lost(&self) -> u32 {
        let mut counted = [0u32; 2];
        let mut size = size_of_val(&counted) as libc::socklen_t;
        // SAFETY: the kernel writes at most `size` bytes to an array of ours.
        unsafe {
            libc::getsockopt(
                self.socket.as_raw_fd(),
                libc::SOL_PACKET,
                STATISTICS,
                counted.as_mut_ptr().cast(),
                &raw mut size,
            );
        }
        counted[1]
    }
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
