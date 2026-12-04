//! List with UnRAR's native headers to retain the packed sizes. RAR_TEST
//! checks integrity and delivers chunks without extracting archive paths.
use super::{
    add_entry_size, check_non_empty, sanitise_entry_name, validate_account, AccountGuard,
    ArchiveDownload, ArchiveEntry, ExtractedArtifact, PendingExtraction, PendingOutput,
    MAX_ARCHIVE_COMPRESSION_RATIO, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_BYTES,
};
use std::{fs::File, io::Write, path::Path, ptr, sync::Mutex};
use unrar_sys as ffi;

// unrar_sys 0.5.8 uses repr(C). The bundled dll.hpp uses pack(1) and
// repurposes part of the reserved tail for optional long-name pointers.
// Only consume the identical prefix. Require enough storage for the entire
// SDK struct and zero the unused tails, including Rust padding, in place.
const _: () = {
    use std::mem::{offset_of, size_of};
    let ptr = size_of::<usize>();
    let names = 2 * 1024 * (1 + size_of::<ffi::WCHAR>());
    assert!(size_of::<ffi::LPARAM>() == ptr);
    assert!(offset_of!(ffi::HeaderDataEx, flags) == names);
    assert!(offset_of!(ffi::HeaderDataEx, file_attr) == names + 10 * 4);
    // 27 unsigned fields, 982 reserved words, hash and four pointers.
    assert!(size_of::<ffi::HeaderDataEx>() >= names + (27 + 982) * 4 + 32 + 4 * ptr);
    assert!(offset_of!(ffi::OpenArchiveDataEx, callback) == 3 * ptr + 6 * 4);
    assert!(size_of::<ffi::OpenArchiveDataEx>() >= (7 + 25) * 4 + 6 * ptr);
};

struct Decoder(*const ffi::Handle);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: The decoder uniquely owns this non-null handle.
        unsafe { ffi::RARCloseArchive(self.0) };
    }
}

impl Decoder {
    fn open(path: &Path, mode: u32) -> Result<(Self, bool), String> {
        // Match the native path representation used by unrar on each platform.
        #[cfg(any(target_os = "linux", target_os = "netbsd"))]
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        #[cfg(not(any(windows, target_os = "linux", target_os = "netbsd")))]
        let name = path
            .to_str()
            .ok_or("Invalid archive path")?
            .chars()
            .map(|c| c as ffi::WCHAR)
            .chain([0])
            .collect::<Vec<_>>();

        let mut data = ffi::OpenArchiveDataEx::new(name.as_ptr(), mode);
        let paths = (data.archive_name, data.archive_name_w);
        // SAFETY: This structure contains only integers, raw pointers and
        // an optional callback. In particular CmtBufW must be null at the
        // SDK's packed offset even if that offset starts in Rust padding.
        unsafe { ptr::write_bytes(ptr::from_mut(&mut data), 0, 1) };
        data.archive_name = paths.0;
        data.archive_name_w = paths.1;
        data.open_mode = mode;
        data.callback = Some(receive);
        // SAFETY: The SDK copies the terminated path and writes the result
        // and archive flags into data during this synchronous call.
        let handle = unsafe { ffi::RAROpenArchiveEx(ptr::from_mut(&mut data)) };
        if handle.is_null() {
            return Err("Cannot open RAR archive".into());
        }
        let decoder = Self(handle);
        if data.open_result != 0 || data.flags & (ffi::ROADF_VOLUME | ffi::ROADF_ENCHEADERS) != 0 {
            return Err("Unsupported or damaged RAR archive".into());
        }
        Ok((decoder, data.flags & ffi::ROADF_SOLID != 0))
    }

    fn next(&mut self) -> Result<Option<ArchiveEntry>, String> {
        let mut raw = ffi::HeaderDataEx::default();
        // SAFETY: The SDK writes into its full-size header. Zero the optional
        // pointer fields, reserved bytes and padding in place. Only the fixed
        // prefix through FileAttr is used by unrar::FileHeader.
        let result = unsafe {
            let data = ptr::from_mut(&mut raw);
            ptr::write_bytes(data, 0, 1);
            ffi::RARReadHeaderEx(self.0, data)
        };
        if result == ffi::ERAR_END_ARCHIVE {
            return Ok(None);
        }
        if result != ffi::ERAR_SUCCESS || raw.flags & !(ffi::RHDF_DIRECTORY | ffi::RHDF_SOLID) != 0
        {
            return Err("Unsupported or damaged RAR entry".into());
        }
        let compressed_size = (u64::from(raw.pack_size_high) << 32) | u64::from(raw.pack_size);
        let header = unrar::FileHeader::from(raw);
        Ok(Some(ArchiveEntry {
            filename: header.filename.to_string_lossy().into_owned(),
            size: header.unpacked_size,
            compressed_size,
            is_dir: header.is_directory(),
        }))
    }

    fn skip(&mut self) -> Result<(), String> {
        // SAFETY: RAR_SKIP takes no destination. Only used in list mode or
        // to seek past independent members of a non-solid archive.
        let status =
            unsafe { ffi::RARProcessFile(self.0, ffi::RAR_SKIP, ptr::null(), ptr::null()) };
        if status != ffi::ERAR_SUCCESS {
            return Err("Cannot advance RAR archive".into());
        }
        Ok(())
    }

    fn decode(&mut self, output: Output<'_>) -> Result<(), String> {
        let context = Mutex::new(output);
        // SAFETY: RAR_TEST has no destination and invokes receive during
        // this call only. Clear the pointer before context leaves the stack.
        let status = unsafe {
            ffi::RARSetCallback(
                self.0,
                Some(receive),
                ptr::from_ref(&context) as ffi::LPARAM,
            );
            let status = ffi::RARProcessFile(self.0, ffi::RAR_TEST, ptr::null(), ptr::null());
            ffi::RARSetCallback(self.0, Some(receive), 0);
            status
        };
        let output = context
            .into_inner()
            .map_err(|_| "RAR decoder interrupted")?;
        validate_account(output.account)?;
        if status != ffi::ERAR_SUCCESS || output.remaining != 0 || output.failed {
            return Err("RAR extraction failed integrity or size validation".into());
        }
        Ok(())
    }
}

struct Output<'a> {
    account: &'a Option<AccountGuard>,
    file: Option<&'a mut File>,
    remaining: u64,
    failed: bool,
}

extern "C" fn receive(
    msg: ffi::UINT,
    context: ffi::LPARAM,
    data: ffi::LPARAM,
    len: ffi::LPARAM,
) -> i32 {
    // Never follow a volume, accept a password prompt or allow an oversized dictionary.
    if msg != ffi::UCM_PROCESSDATA || context == 0 {
        return -1;
    }
    std::panic::catch_unwind(|| {
        // SAFETY: decode registered this live context for the duration of
        // RAR_TEST. The mutex serializes access to the output.
        let context = unsafe { &*(context as *const Mutex<Output<'_>>) };
        let Ok(mut output) = context.lock() else {
            return -1;
        };
        if output.failed
            || len < 0
            || len as u64 > output.remaining
            || (len > 0 && data == 0)
            || validate_account(output.account).is_err()
        {
            output.failed = true;
            return -1;
        }
        if len > 0 {
            if let Some(file) = &mut output.file {
                // SAFETY: UCM_PROCESSDATA supplies len readable bytes until
                // this callback returns. The remaining count bounds len.
                let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) };
                if file.write_all(bytes).is_err() {
                    output.failed = true;
                    return -1;
                }
            }
        }
        output.remaining -= len as u64;
        0
    })
    .unwrap_or(-1)
}

pub(super) fn rar_operation(
    path: &Path,
    setup: &ArchiveDownload,
    index: Option<usize>,
    filename: &str,
) -> Result<PendingOutput, String> {
    validate_account(&setup.account)?;
    let archive_bytes = std::fs::metadata(path)
        .map_err(|e| e.to_string())?
        .len()
        .max(1);
    let ratio_limit = archive_bytes.saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO);
    let (mut listing, solid) = Decoder::open(path, ffi::RAR_OM_LIST)?;
    let mut entries = Vec::new();
    let mut total = 0;
    while let Some(entry) = listing.next()? {
        if entries.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "Archive contains more than {MAX_ARCHIVE_ENTRIES} entries"
            ));
        }
        total = add_entry_size(total, entry.size)?;
        if total > ratio_limit {
            return Err("Archive exceeds the compression ratio limit".into());
        }
        if entry.compressed_size > archive_bytes || (entry.is_dir && entry.size != 0) {
            return Err("Invalid RAR member size".into());
        }
        entries.push(entry);
        listing.skip()?;
    }
    drop(listing);
    validate_account(&setup.account)?;
    check_non_empty(&entries, filename, "RAR")?;
    let Some(target) = index else {
        return Ok(PendingOutput::Entries(entries));
    };
    let selected = entries.get(target).ok_or("Archive entry index not found")?;
    if selected.is_dir {
        return Err("Cannot extract a directory entry".into());
    }

    let (mut decoder, still_solid) = Decoder::open(path, ffi::RAR_OM_EXTRACT)?;
    if solid != still_solid {
        return Err("RAR archive changed during extraction".into());
    }
    let name = sanitise_entry_name(&selected.filename, target);
    let (artifact, mut file) = ExtractedArtifact::create(&setup.root, &name)?;
    for (i, entry) in entries[..=target].iter().enumerate() {
        validate_account(&setup.account)?;
        if decoder.next()?.as_ref() != Some(entry)
            || entry.size > MAX_ARCHIVE_ENTRY_BYTES.min(ratio_limit)
        {
            return Err("RAR archive changed during extraction".into());
        }
        if i != target && !solid {
            decoder.skip()?;
        } else {
            // Solid predecessors must decode for the dictionary. Bound each
            // one but discard its bytes instead of writing it to disk.
            decoder.decode(Output {
                account: &setup.account,
                file: (i == target).then_some(&mut file),
                remaining: entry.size,
                failed: false,
            })?;
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    validate_account(&setup.account)?;
    Ok(PendingOutput::Extracted(PendingExtraction {
        artifact,
        filename: name,
        size: selected.size,
    }))
}
