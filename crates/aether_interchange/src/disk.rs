//! Files on this computer, for the editor, the command line and agents. Browsers have none.

use std::io::{Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use aether_core::{EntityId, Scene};

use crate::link::{self, FileInfo, Package, RenderSound};
use crate::textures::{self, TextureFormat};
use crate::{
    Exported, Format, Imported, RecordSoft, Source, export_for_unreal, export_with, import,
};

/// The size up to which files are read.
const MAX_BYTES: u64 = 2 << 30;

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(Error::new(ErrorKind::FileTooLarge, "it is larger than 2 GiB"));
    }
    Ok(data)
}

/// Finds files that the file at `path` refers to. Links that lead out of its folder count as
/// missing, so that a file from elsewhere cannot bring in others of this computer.
pub fn beside(path: &Path) -> impl Fn(&str) -> Option<Vec<u8>> + use<> {
    let folder = path.parent().map(Path::to_owned).unwrap_or_default();
    let folder = if folder.as_os_str().is_empty() { PathBuf::from(".") } else { folder };
    let folder = folder.canonicalize().ok();
    move |name| {
        let folder = folder.as_ref().filter(|_| aether_core::layers::is_inside(name))?;
        let path = folder.join(name).canonicalize().ok()?;
        if path.starts_with(folder) && path.is_file() { read(&path).ok() } else { None }
    }
}

/// The command that adds a file, of the format that its name ends with, to a scene.
pub fn import_file(scene: &Scene, path: &Path) -> Result<Imported, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let failed = |e: &dyn std::fmt::Display| format!("could not read {}: {e}", path.display());
    let format = Format::of_path(&name).ok_or_else(|| unknown(&name))?;
    let data = read(path).map_err(|e| failed(&e))?;
    let source = Source { name: &name, data: &data, files: &beside(path) };
    import(scene, format, &source).map_err(|e| failed(&e))
}

/// The content of a file, compared by names with what was read from it before.
pub fn read_package(path: &Path, data: &[u8], file: FileInfo) -> Result<Package, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let format = Format::of_path(&name).ok_or_else(|| unknown(&name))?;
    let source = Source { name: &name, data, files: &beside(path) };
    link::from_file(format, &source, file).map_err(|e| e.to_string())
}

fn unknown(name: &str) -> String {
    let known = Format::import_extensions().join(", ");
    format!("{name:?} has no known kind of file. Known are: {known}")
}

/// Writes a scene, or one entity with its children, and gives the paths of the new files and what
/// was lost. Existing files are only replaced if `replace` is set. With `for_unreal`, a `.glb` file
/// gets the notes of [`export_for_unreal`] beside it, which also needs `record`. `render` is for
/// [`export_with`].
pub fn export_file(
    scene: &Scene,
    root: Option<EntityId>,
    path: &Path,
    replace: bool,
    for_unreal: Option<RecordSoft<'_>>,
    render: RenderSound<'_>,
) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let format = Format::of_path(&name).ok_or_else(|| unknown(&name))?;
    let stem = name.rsplit_once('.').map_or(&*name, |(stem, _)| stem);
    if for_unreal.is_some() && format != Format::Glb {
        return Err("files for Unreal end with .glb".to_owned());
    }
    let out = if let Some(record) = for_unreal {
        export_for_unreal(scene, root, stem, render, record)
    } else {
        export_with(scene, root, format, stem, render)
    };
    let mut out = out.map_err(|e| e.to_string())?;
    // Some formats have several endings.
    out.files[0].0.clone_from(&name);
    let folder = path.parent().map(Path::to_owned).unwrap_or_default();
    let paths = write(&folder, &out, replace)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok((paths, out.warnings))
}

/// Turns an image into another format, by the ends of the names, and says what was lost.
pub fn convert_image(
    input: &Path,
    output: &Path,
    replace: bool,
) -> Result<(PathBuf, Option<&'static str>), String> {
    let format = TextureFormat::of_path(&output.to_string_lossy()).ok_or_else(|| {
        let known = TextureFormat::import_extensions().join(", ");
        format!("images can only become other images: {known}")
    })?;
    let data = read(input).map_err(|e| format!("could not read {}: {e}", input.display()))?;
    let (image, lost) = textures::read(&data)?;
    let name = output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let files = vec![(name, textures::write(&image, format)?)];
    let folder = output.parent().map(Path::to_owned).unwrap_or_default();
    let mut paths = write(&folder, &Exported { files, warnings: Vec::new() }, replace)
        .map_err(|e| format!("could not write {}: {e}", output.display()))?;
    Ok((paths.remove(0), lost))
}

/// Writes all files of an export into a folder. Unless `replace` is set, nothing is written if one
/// of them exists.
pub fn write(folder: &Path, out: &Exported, replace: bool) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = Vec::with_capacity(out.files.len());
    for (name, _) in &out.files {
        if !aether_core::layers::is_inside(name) {
            return Err(Error::new(ErrorKind::InvalidInput, format!("{name:?} is no file name")));
        }
        let path = folder.join(name);
        if !replace && path.exists() {
            let text = format!("{} exists already", path.display());
            return Err(Error::new(ErrorKind::AlreadyExists, text));
        }
        paths.push(path);
    }
    // The file itself comes last, so that it never refers to files that are not there yet.
    for (path, (_, data)) in paths.iter().zip(&out.files).rev() {
        if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let mut options = std::fs::File::options();
        options.write(true);
        if replace {
            options.create(true).truncate(true)
        } else {
            options.create_new(true)
        };
        let mut file = options.open(path)?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    Ok(paths)
}
