//! Pure-Rust AMD64 COFF `.rsrc` object generator.
//!
//! Avoids invoking external `windres` / `rc.exe` / `zig rc` when cross-compiling
//! `x86_64-pc-windows-gnu` binaries with `zig cc`.

pub const RT_ICON: u32 = 3;
pub const RT_GROUP_ICON: u32 = 14;
pub const RT_MANIFEST: u32 = 24;
pub const LANG_EN_US: u32 = 0x0409;

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
const IMAGE_REL_AMD64_ADDR32NB: u16 = 0x0003;
const IMAGE_SYM_CLASS_STATIC: u8 = 3;

pub const DEFAULT_MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="0.1.0.0"
    processorArchitecture="amd64"
    name="DualAudio.App"
    type="win32"
  />
  <description>DualAudio - Dual Headphone Audio Mirror</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

#[derive(Clone, Debug)]
pub struct ResourceItem {
    pub res_type: u32,
    pub res_id: u32,
    pub lang: u32,
    pub data: Vec<u8>,
}

fn push_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    buf.extend_from_slice(&id_entries.to_le_bytes()); // NumberOfIdEntries
}

fn push_dir_entry(buf: &mut Vec<u8>, id: u32, offset_to_data: u32, is_subdir: bool) {
    buf.extend_from_slice(&id.to_le_bytes());
    let off = if is_subdir {
        0x8000_0000 | offset_to_data
    } else {
        offset_to_data
    };
    buf.extend_from_slice(&off.to_le_bytes());
}

fn align_to(buf: &mut Vec<u8>, align: usize) {
    while buf.len() % align != 0 {
        buf.push(0);
    }
}

/// Builds a 3-level Windows `.rsrc` section (Type -> ID -> Lang -> DataEntry -> payload)
/// plus the offsets inside `.rsrc` of each `IMAGE_RESOURCE_DATA_ENTRY.OffsetToData` field
/// that requires an `IMAGE_REL_AMD64_ADDR32NB` relocation.
pub fn build_rsrc_section(items: &[ResourceItem]) -> (Vec<u8>, Vec<u32>) {
    assert!(!items.is_empty(), "resource list must not be empty");

    // Sort strictly by (type, id, lang) as required by Windows resource directory binary search.
    let mut sorted: Vec<ResourceItem> = items.to_vec();
    sorted.sort_by_key(|it| (it.res_type, it.res_id, it.lang));

    // Group: type -> Vec<(id, Vec<(lang, data_idx)>)>
    let mut types: Vec<(u32, Vec<(u32, Vec<(u32, usize)>)>)> = Vec::new();
    for (idx, it) in sorted.iter().enumerate() {
        let type_entry = match types.last_mut() {
            Some(last) if last.0 == it.res_type => last,
            _ => {
                types.push((it.res_type, Vec::new()));
                types.last_mut().unwrap()
            }
        };
        let id_entry = match type_entry.1.last_mut() {
            Some(last) if last.0 == it.res_id => last,
            _ => {
                type_entry.1.push((it.res_id, Vec::new()));
                type_entry.1.last_mut().unwrap()
            }
        };
        id_entry.1.push((it.lang, idx));
    }

    // Compute exact section layout sizes.
    let root_dir_off = 0usize;
    let root_dir_size = 16 + types.len() * 8;

    let mut cur = root_dir_size;
    let mut type_dir_offs = Vec::with_capacity(types.len());
    for (_, ids) in &types {
        type_dir_offs.push(cur);
        cur += 16 + ids.len() * 8;
    }

    let mut id_dir_offs: Vec<Vec<usize>> = Vec::with_capacity(types.len());
    for (_, ids) in &types {
        let mut inner = Vec::with_capacity(ids.len());
        for (_, langs) in ids {
            inner.push(cur);
            cur += 16 + langs.len() * 8;
        }
        id_dir_offs.push(inner);
    }

    let mut data_entry_offs = vec![0usize; sorted.len()];
    for (_, ids) in &types {
        for (_, langs) in ids {
            for &(_, idx) in langs {
                data_entry_offs[idx] = cur;
                cur += 16; // IMAGE_RESOURCE_DATA_ENTRY
            }
        }
    }

    // Align payload region to 8 bytes.
    let data_region_start = (cur + 7) & !7;
    let mut data_payload_offs = vec![0usize; sorted.len()];
    let mut pcur = data_region_start;
    for (idx, it) in sorted.iter().enumerate() {
        pcur = (pcur + 3) & !3;
        data_payload_offs[idx] = pcur;
        pcur += it.data.len();
    }

    let mut rsrc = Vec::with_capacity((pcur + 7) & !7);
    let mut reloc_offsets = Vec::with_capacity(sorted.len());

    // Root directory (Type level)
    assert_eq!(rsrc.len(), root_dir_off);
    push_dir_header(&mut rsrc, types.len() as u16);
    for (ti, (res_type, _)) in types.iter().enumerate() {
        push_dir_entry(&mut rsrc, *res_type, type_dir_offs[ti] as u32, true);
    }

    // Type-level directories (ID level)
    for (ti, (_, ids)) in types.iter().enumerate() {
        assert_eq!(rsrc.len(), type_dir_offs[ti]);
        push_dir_header(&mut rsrc, ids.len() as u16);
        for (ii, (res_id, _)) in ids.iter().enumerate() {
            push_dir_entry(&mut rsrc, *res_id, id_dir_offs[ti][ii] as u32, true);
        }
    }

    // ID-level directories (Language level)
    for (ti, (_, ids)) in types.iter().enumerate() {
        for (ii, (_, langs)) in ids.iter().enumerate() {
            assert_eq!(rsrc.len(), id_dir_offs[ti][ii]);
            push_dir_header(&mut rsrc, langs.len() as u16);
            for &(lang, idx) in langs {
                push_dir_entry(&mut rsrc, lang, data_entry_offs[idx] as u32, false);
            }
        }
    }

    // IMAGE_RESOURCE_DATA_ENTRY array
    for (idx, it) in sorted.iter().enumerate() {
        assert_eq!(rsrc.len(), data_entry_offs[idx]);
        reloc_offsets.push(rsrc.len() as u32); // OffsetToData field needs ADDR32NB relocation
        rsrc.extend_from_slice(&(data_payload_offs[idx] as u32).to_le_bytes()); // OffsetToData (section-relative addend)
        rsrc.extend_from_slice(&(it.data.len() as u32).to_le_bytes()); // Size
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // CodePage
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // Reserved
    }

    // Resource payloads
    align_to(&mut rsrc, 8);
    for (idx, it) in sorted.iter().enumerate() {
        while rsrc.len() < data_payload_offs[idx] {
            rsrc.push(0);
        }
        rsrc.extend_from_slice(&it.data);
    }
    align_to(&mut rsrc, 4);

    (rsrc, reloc_offsets)
}

/// Builds a complete AMD64 COFF object file containing only the `.rsrc` section,
/// ready to be passed directly to `lld` / `zig cc` when linking a Windows PE executable.
pub fn build_coff_rsrc_object(items: &[ResourceItem]) -> Vec<u8> {
    let (rsrc, reloc_offsets) = build_rsrc_section(items);

    const COFF_HDR_SIZE: u32 = 20;
    const SEC_HDR_SIZE: u32 = 40;
    const RELOC_SIZE: u32 = 10;
    const SYM_SIZE: u32 = 18;

    let ptr_raw_data = COFF_HDR_SIZE + SEC_HDR_SIZE;
    let raw_size = rsrc.len() as u32;
    let ptr_relocs = ptr_raw_data + raw_size;
    let num_relocs = reloc_offsets.len() as u16;
    let ptr_symtab = ptr_relocs + (reloc_offsets.len() as u32) * RELOC_SIZE;
    let num_syms = 1u32;

    let mut obj = Vec::with_capacity((ptr_symtab + num_syms * SYM_SIZE + 4) as usize);

    // IMAGE_FILE_HEADER (20 bytes)
    obj.extend_from_slice(&IMAGE_FILE_MACHINE_AMD64.to_le_bytes()); // Machine
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&ptr_symtab.to_le_bytes()); // PointerToSymbolTable
    obj.extend_from_slice(&num_syms.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // IMAGE_SECTION_HEADER ".rsrc" (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0"); // Name[8]
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&raw_size.to_le_bytes()); // SizeOfRawData
    obj.extend_from_slice(&ptr_raw_data.to_le_bytes()); // PointerToRawData
    obj.extend_from_slice(&ptr_relocs.to_le_bytes()); // PointerToRelocations
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&num_relocs.to_le_bytes()); // NumberOfRelocations
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&(IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ).to_le_bytes());

    // Section data
    obj.extend_from_slice(&rsrc);

    // Relocations (IMAGE_RELOCATION: 10 bytes packed)
    for &va in &reloc_offsets {
        obj.extend_from_slice(&va.to_le_bytes()); // VirtualAddress (offset within .rsrc)
        obj.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex = 0 (".rsrc")
        obj.extend_from_slice(&IMAGE_REL_AMD64_ADDR32NB.to_le_bytes()); // Type = ADDR32NB
    }

    // Symbol table (single section symbol ".rsrc", 18 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0"); // ShortName
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(IMAGE_SYM_CLASS_STATIC); // StorageClass = STATIC
    obj.push(0); // NumberOfAuxSymbols

    // String table (empty: just 4-byte length = 4)
    obj.extend_from_slice(&4u32.to_le_bytes());

    obj
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u16(b: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([b[off], b[off + 1]])
    }

    fn read_u32(b: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
    }

    #[test]
    fn coff_rsrc_object_structure_and_tree_are_valid() {
        let items = vec![
            ResourceItem {
                res_type: RT_MANIFEST,
                res_id: 1,
                lang: LANG_EN_US,
                data: DEFAULT_MANIFEST_XML.as_bytes().to_vec(),
            },
            ResourceItem {
                res_type: RT_ICON,
                res_id: 1,
                lang: LANG_EN_US,
                data: vec![0x11, 0x22, 0x33, 0x44],
            },
            ResourceItem {
                res_type: RT_GROUP_ICON,
                res_id: 1,
                lang: LANG_EN_US,
                data: vec![0xAA; 20],
            },
        ];

        let obj = build_coff_rsrc_object(&items);
        // Header checks
        assert_eq!(read_u16(&obj, 0), IMAGE_FILE_MACHINE_AMD64);
        assert_eq!(read_u16(&obj, 2), 1);
        let ptr_symtab = read_u32(&obj, 8) as usize;
        assert_eq!(read_u32(&obj, 12), 1);

        // Section checks
        assert_eq!(&obj[20..28], b".rsrc\0\0\0");
        let raw_size = read_u32(&obj, 36) as usize;
        let ptr_raw = read_u32(&obj, 40) as usize;
        let ptr_relocs = read_u32(&obj, 44) as usize;
        let n_relocs = read_u16(&obj, 52) as usize;
        assert_eq!(n_relocs, 3);
        assert_eq!(ptr_raw, 60);
        assert_eq!(ptr_relocs, ptr_raw + raw_size);
        assert_eq!(ptr_symtab, ptr_relocs + n_relocs * 10);
        assert_eq!(obj.len(), ptr_symtab + 18 + 4);

        // Symbol checks
        assert_eq!(&obj[ptr_symtab..ptr_symtab + 8], b".rsrc\0\0\0");
        assert_eq!(read_u16(&obj, ptr_symtab + 12), 1);
        assert_eq!(obj[ptr_symtab + 16], IMAGE_SYM_CLASS_STATIC);

        // Walk the .rsrc tree and verify sorted types (3, 14, 24) and payload contents.
        let rsrc = &obj[ptr_raw..ptr_raw + raw_size];
        assert_eq!(read_u16(rsrc, 12), 0); // named entries
        assert_eq!(read_u16(rsrc, 14), 3); // 3 types

        let expected_types = [RT_ICON, RT_GROUP_ICON, RT_MANIFEST];
        for (i, &exp_type) in expected_types.iter().enumerate() {
            let entry_off = 16 + i * 8;
            assert_eq!(read_u32(rsrc, entry_off), exp_type);
            let sub_off = read_u32(rsrc, entry_off + 4);
            assert_ne!(sub_off & 0x8000_0000, 0);
            let id_dir = (sub_off & 0x7FFF_FFFF) as usize;
            assert_eq!(read_u16(rsrc, id_dir + 14), 1);
            assert_eq!(read_u32(rsrc, id_dir + 16), 1);
            let lang_dir = (read_u32(rsrc, id_dir + 20) & 0x7FFF_FFFF) as usize;
            assert_eq!(read_u16(rsrc, lang_dir + 14), 1);
            assert_eq!(read_u32(rsrc, lang_dir + 16), LANG_EN_US);
            let data_entry = read_u32(rsrc, lang_dir + 20) as usize;
            assert_eq!(read_u32(rsrc, data_entry + 8), 0); // CodePage
            let payload_off = read_u32(rsrc, data_entry) as usize;
            let payload_len = read_u32(rsrc, data_entry + 4) as usize;
            if exp_type == RT_MANIFEST {
                let text = std::str::from_utf8(&rsrc[payload_off..payload_off + payload_len]).unwrap();
                assert!(text.contains("Microsoft.Windows.Common-Controls"));
                assert!(text.contains("PerMonitorV2"));
            } else if exp_type == RT_ICON {
                assert_eq!(&rsrc[payload_off..payload_off + payload_len], &[0x11, 0x22, 0x33, 0x44]);
            }

            // Confirm relocation targets this IMAGE_RESOURCE_DATA_ENTRY.OffsetToData.
            let rel_va = read_u32(&obj, ptr_relocs + i * 10) as usize;
            let rel_sym = read_u32(&obj, ptr_relocs + i * 10 + 4);
            let rel_type = read_u16(&obj, ptr_relocs + i * 10 + 8);
            assert_eq!(rel_va, data_entry);
            assert_eq!(rel_sym, 0);
            assert_eq!(rel_type, IMAGE_REL_AMD64_ADDR32NB);
        }
    }
}
