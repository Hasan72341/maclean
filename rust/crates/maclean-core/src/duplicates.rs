use crate::fastwalk;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub size: i64,
    pub hash: String,
    pub paths: Vec<String>,
}

impl DuplicateGroup {
    pub fn wasted_bytes(&self) -> i64 {
        self.size * (self.paths.len().saturating_sub(1) as i64).max(0)
    }
}

const PACKAGE_EXTENSIONS: [&str; 12] = [
    "app",
    "bundle",
    "framework",
    "plugin",
    "appex",
    "xpc",
    "photoslibrary",
    "musiclibrary",
    "kext",
    "rtfd",
    "playground",
    "scptd",
];

fn is_package_dir(name: &str, is_dir: bool) -> bool {
    if !is_dir {
        return false;
    }
    Path::new(name)
        .extension()
        .map(|value| {
            PACKAGE_EXTENSIONS.contains(&value.to_string_lossy().to_lowercase().as_str())
        })
        .unwrap_or(false)
}

fn collect_files(dir: &Path, min_bytes: i64, out: &mut Vec<(PathBuf, i64)>) {
    let entries = fastwalk::read_dir(dir);
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in &entries {
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = dir.join(&entry.name);
        if entry.is_dir {
            if !is_package_dir(&entry.name, true) {
                subdirs.push(path);
            }
            continue;
        }
        if entry.logical_size < min_bytes {
            continue;
        }
        out.push((path, entry.logical_size));
    }
    let children: Vec<Vec<(PathBuf, i64)>> = subdirs
        .par_iter()
        .map(|child| {
            let mut found = Vec::new();
            collect_files(child, min_bytes, &mut found);
            found
        })
        .collect();
    for mut found in children {
        out.append(&mut found);
    }
}

fn collect_files_sequential(dir: &Path, min_bytes: i64, out: &mut Vec<(PathBuf, i64)>) {
    let entries = fastwalk::read_dir(dir);
    for entry in &entries {
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = dir.join(&entry.name);
        if entry.is_dir {
            if !is_package_dir(&entry.name, true) {
                collect_files_sequential(&path, min_bytes, out);
            }
            continue;
        }
        if entry.logical_size < min_bytes {
            continue;
        }
        out.push((path, entry.logical_size));
    }
}

pub fn scan(directories: &[PathBuf], min_bytes: i64) -> Vec<DuplicateGroup> {
    let mut by_size: HashMap<i64, Vec<PathBuf>> = HashMap::new();
    let mut seen = HashSet::new();
    for directory in directories {
        let directory = PathBuf::from(crate::safety::resolve(&directory.to_string_lossy()));
        let mut files = Vec::new();
        collect_files(&directory, min_bytes, &mut files);
        for (path, size) in files {
            if seen.insert(path.clone()) {
                by_size.entry(size).or_default().push(path);
            }
        }
    }

    let mut candidates: Vec<(i64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));

    let mut groups: Vec<DuplicateGroup> = candidates
        .par_iter()
        .flat_map_iter(|(size, paths)| {
            let mut by_hash: HashMap<String, Vec<String>> = HashMap::new();
            for path in paths {
                let Some(hash) = sha256_file(path) else {
                    continue;
                };
                by_hash
                    .entry(hash)
                    .or_default()
                    .push(path.to_string_lossy().into_owned());
            }
            by_hash
                .into_iter()
                .filter(|(_, matches)| matches.len() > 1)
                .map(|(hash, mut matches)| {
                    matches.sort();
                    DuplicateGroup {
                        size: *size,
                        hash,
                        paths: matches,
                    }
                })
                .collect::<Vec<DuplicateGroup>>()
        })
        .collect();

    groups.sort_by(|lhs, rhs| {
        rhs.wasted_bytes()
            .cmp(&lhs.wasted_bytes())
            .then_with(|| lhs.hash.cmp(&rhs.hash))
    });
    groups
}

pub fn sha256_file(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{:02x}", byte));
    }
    Some(hex)
}

/// Check a scanned duplicate again without following a substituted symlink.
/// Return its identity only when its contents and metadata stayed stable while
/// hashing, so callers can check the same file immediately before removal.
pub fn verified_copy(path: &Path, expected_hash: &str, expected_size: i64) -> Option<std::fs::Metadata> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    let before = file.metadata().ok()?;
    if !before.is_file() || before.len() != u64::try_from(expected_size).ok()? {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 { break; }
        hasher.update(&buffer[..count]);
    }
    let hash = format!("{:x}", hasher.finalize());
    let after = file.metadata().ok()?;
    let current = std::fs::symlink_metadata(path).ok()?;
    (hash == expected_hash && same_metadata(&before, &after) && same_metadata(&before, &current)).then_some(before)
}

fn same_metadata(before: &std::fs::Metadata, current: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    current.is_file() && current.dev() == before.dev() && current.ino() == before.ino()
        && current.len() == before.len() && current.mtime() == before.mtime()
        && current.mtime_nsec() == before.mtime_nsec() && current.ctime() == before.ctime()
        && current.ctime_nsec() == before.ctime_nsec()
}

pub fn copy_unchanged(path: &Path, verified: &std::fs::Metadata) -> bool {
    std::fs::symlink_metadata(path).map(|current| same_metadata(verified, &current)).unwrap_or(false)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimilarImageGroup {
    pub paths: Vec<String>,
    pub bytes: i64,
}

const IMAGE_EXTENSIONS: [&str; 10] = [
    "jpg", "jpeg", "png", "heic", "heif", "tiff", "tif", "bmp", "gif", "webp",
];

fn is_image(name: &str) -> bool {
    Path::new(name)
        .extension()
        .map(|value| IMAGE_EXTENSIONS.contains(&value.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn scan_similar_images(
    directories: &[PathBuf],
    max_distance: u32,
    min_bytes: i64,
    max_images: usize,
) -> Vec<SimilarImageGroup> {
    let mut candidates: Vec<(PathBuf, i64)> = Vec::new();
    let mut seen = HashSet::new();
    for directory in directories {
        if candidates.len() >= max_images {
            break;
        }
        let directory = PathBuf::from(crate::safety::resolve(&directory.to_string_lossy()));
        let mut found = Vec::new();
        collect_files_sequential(&directory, min_bytes, &mut found);
        for (path, size) in found {
            if is_image(&path.to_string_lossy()) && seen.insert(path.clone()) {
                candidates.push((path, size));
                if candidates.len() >= max_images {
                    break;
                }
            }
        }
    }

    let hashed: Vec<(PathBuf, i64, u64)> = candidates
        .par_iter()
        .filter_map(|(path, size)| d_hash(path).map(|hash| (path.clone(), *size, hash)))
        .collect();

    let mut clusters: Vec<(u64, Vec<String>, i64)> = Vec::new();
    for (path, size, hash) in hashed {
        let found = clusters
            .iter()
            .position(|(cluster_hash, _, _)| (cluster_hash ^ hash).count_ones() <= max_distance);
        match found {
            Some(index) => {
                clusters[index].1.push(path.to_string_lossy().into_owned());
                clusters[index].2 += size;
            }
            None => clusters.push((
                hash,
                vec![path.to_string_lossy().into_owned()],
                size,
            )),
        }
    }

    let mut groups: Vec<SimilarImageGroup> = clusters
        .into_iter()
        .filter(|(_, paths, _)| paths.len() > 1)
        .map(|(_, mut paths, bytes)| {
            paths.sort();
            SimilarImageGroup { paths, bytes }
        })
        .collect();
    groups.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.paths.first().cmp(&rhs.paths.first()))
    });
    groups
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[allow(clippy::duplicated_attributes)]
#[link(name = "CoreFoundation", kind = "framework")]
#[link(name = "CoreGraphics", kind = "framework")]
#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        buffer: *const u8,
        length: isize,
        is_directory: bool,
    ) -> *const c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFNumberCreate(
        allocator: *const c_void,
        the_type: i32,
        value_ptr: *const c_void,
    ) -> *const c_void;
    fn CFRelease(value: *const c_void);

    fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: *const c_void,
        index: usize,
        options: *const c_void,
    ) -> *const c_void;
    fn CGColorSpaceCreateDeviceGray() -> *const c_void;
    #[allow(clippy::too_many_arguments)]
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *const c_void,
        bitmap_info: u32,
    ) -> *const c_void;
    fn CGContextDrawImage(context: *const c_void, rect: CGRect, image: *const c_void);

    static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
    static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
    static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
    static kCGImageSourceShouldCacheImmediately: *const c_void;
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

/// Difference hash of a 9×8 grayscale thumbnail, the same algorithm the Swift
/// backend gets from ImageIO and CoreGraphics.
pub fn d_hash(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            false,
        );
        if url.is_null() {
            return None;
        }
        let max_pixel = 64i64;
        let number = CFNumberCreate(std::ptr::null(), 4, &max_pixel as *const i64 as *const c_void);
        if number.is_null() {
            CFRelease(url);
            return None;
        }
        let keys: [*const c_void; 4] = [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
            kCGImageSourceShouldCacheImmediately,
        ];
        let values: [*const c_void; 4] = [
            kCFBooleanTrue,
            kCFBooleanTrue,
            number,
            kCFBooleanFalse,
        ];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            4,
            &kCFTypeDictionaryKeyCallBacks as *const u8 as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const u8 as *const c_void,
        );
        let source = CGImageSourceCreateWithURL(url, std::ptr::null());
        if source.is_null() || options.is_null() {
            if !source.is_null() {
                CFRelease(source);
            }
            if !options.is_null() {
                CFRelease(options);
            }
            CFRelease(number);
            CFRelease(url);
            return None;
        }
        let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
        if image.is_null() {
            CFRelease(source);
            CFRelease(options);
            CFRelease(number);
            CFRelease(url);
            return None;
        }

        let width = 9usize;
        let height = 8usize;
        let mut pixels = vec![0u8; width * height];
        let color_space = CGColorSpaceCreateDeviceGray();
        if color_space.is_null() {
            CFRelease(image);
            CFRelease(source);
            CFRelease(options);
            CFRelease(number);
            CFRelease(url);
            return None;
        }
        let context = CGBitmapContextCreate(
            pixels.as_mut_ptr() as *mut c_void,
            width,
            height,
            8,
            width,
            color_space,
            0,
        );
        if context.is_null() {
            CFRelease(color_space);
            CFRelease(image);
            CFRelease(source);
            CFRelease(options);
            CFRelease(number);
            CFRelease(url);
            return None;
        }
        CGContextDrawImage(
            context,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: width as f64,
                    height: height as f64,
                },
            },
            image,
        );

        let mut hash = 0u64;
        let mut bit = 0u32;
        for y in 0..height {
            for x in 0..(width - 1) {
                let left = pixels[y * width + x];
                let right = pixels[y * width + x + 1];
                if left > right {
                    hash |= 1u64 << bit;
                }
                bit += 1;
            }
        }

        CFRelease(context);
        CFRelease(color_space);
        CFRelease(image);
        CFRelease(source);
        CFRelease(options);
        CFRelease(number);
        CFRelease(url);
        Some(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn finds_exact_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("one.bin");
        let second = dir.path().join("two.bin");
        let payload = vec![9u8; 2048];
        File::create(&first).unwrap().write_all(&payload).unwrap();
        File::create(&second).unwrap().write_all(&payload).unwrap();
        File::create(dir.path().join("other.bin"))
            .unwrap()
            .write_all(&vec![1u8; 2048])
            .unwrap();

        let groups = scan(&[dir.path().to_path_buf()], 1024);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].paths.len(), 2);
        assert_eq!(groups[0].wasted_bytes(), 2048);
    }

    #[test]
    fn overlapping_roots_do_not_make_a_file_its_own_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("nested");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("only.bin"), b"only copy").unwrap();
        assert!(scan(&[dir.path().to_path_buf(), child], 1).is_empty());
    }
}
