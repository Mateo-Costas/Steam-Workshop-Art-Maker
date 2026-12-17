//! "Export ZIP" of step 4 (`ui/logic/upload.export_steam_pack`): the fragments
//! plus a LEEME.txt with the upload instructions, in one deflated archive.

use std::io::Write;
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;

use crate::Result;

/// Path of the pack: `{fragments dir}/{source stem}_steam_pack.zip`.
pub fn pack_path(fragments: &[PathBuf], source: &Path) -> Option<PathBuf> {
    let dir = fragments.first()?.parent()?;
    Some(dir.join(format!(
        "{}_steam_pack.zip",
        crate::workspace::stem_of(source)
    )))
}

/// Write `fragments` (stored by file name) and `readme` as LEEME.txt into `zip_path`.
pub fn write_pack(zip_path: &Path, fragments: &[PathBuf], readme: &str) -> Result<PathBuf> {
    let file = std::fs::File::create(zip_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for fragment in fragments {
        zip.start_file(crate::workspace::name_of(fragment), options)
            .map_err(crate::models::zip_err)?;
        zip.write_all(&std::fs::read(fragment)?)?;
    }
    zip.start_file("LEEME.txt", options)
        .map_err(crate::models::zip_err)?;
    zip.write_all(readme.as_bytes())?;
    zip.finish().map_err(crate::models::zip_err)?;
    Ok(zip_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn packs_fragments_and_readme() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("x_part_1.gif");
        let b = dir.path().join("x_part_2.gif");
        std::fs::write(&a, b"GIF89a-1").unwrap();
        std::fs::write(&b, b"GIF89a-2").unwrap();
        let fragments = vec![a, b];
        let zip_path = pack_path(&fragments, Path::new("C:/media/x.gif")).unwrap();
        assert_eq!(zip_path, dir.path().join("x_steam_pack.zip"));
        write_pack(&zip_path, &fragments, "Formato: ñ").unwrap();

        let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let names: Vec<String> = archive
            .file_names()
            .map(|n| n.unwrap().to_string())
            .collect();
        assert_eq!(names, ["x_part_1.gif", "x_part_2.gif", "LEEME.txt"]);
        let mut text = String::new();
        archive
            .by_name("LEEME.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "Formato: ñ");
        let member = archive.by_name("x_part_2.gif").unwrap();
        assert_eq!(member.compression(), zip::CompressionMethod::Deflated);
    }
}
