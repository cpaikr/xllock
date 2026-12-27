//! Windows volume and handle operations missing from stable std. Keep path
//! resolution, access modes and the cleanup policy in the safe caller.

use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_DISPOSITION_INFO, FileDispositionInfo, GetDriveTypeW, GetFileInformationByHandle,
    SetFileInformationByHandle,
};

/// A mapped network drive also has a DOS drive letter. Only accept fixed disks.
#[allow(unsafe_code)]
pub fn fixed_drive(letter: u8) -> bool {
    const DRIVE_FIXED: u32 = 3;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: root is a live, NUL-terminated UTF-16 buffer for this call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

/// Returns whether the open file has just one directory entry.
#[allow(unsafe_code)]
pub fn single_link(file: &File) -> io::Result<bool> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The borrowed file remains open and info is a writable native
    // structure for the duration of the synchronous call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks == 1)
}

/// Mark the object identified by this handle for deletion on close.
/// Requires DELETE access. Never reopens the file by name.
#[allow(unsafe_code)]
pub fn delete_on_close(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: The live file handle and the input buffer are borrowed until
    // return. The class, structure type and byte count correspond exactly.
    let success = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
