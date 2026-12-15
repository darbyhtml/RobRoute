//! Only enumerate a single directory requested by the user. No Explorer extensions.
use super::*;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
const PAGE: usize = 6;
#[derive(Clone, PartialEq, Default)]
pub(super) struct Folder {
    pub path: PathBuf,
    pub rows: Vec<(PathBuf, bool)>,
    pub offset: usize,
    pub more: bool,
    pub error: bool,
}
impl Folder {
    fn load(path: PathBuf, offset: usize) -> Self {
        let mut f = Self {
            path,
            offset,
            ..Default::default()
        };
        if f.path.as_os_str().is_empty() {
            let mask = unsafe { GetLogicalDrives() };
            for i in 0..26 {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let drive = format!("{}:\\", (b'A' + i) as char);
                // Removable, fixed and RAM disks. Skip network mappings.
                if matches!(unsafe { GetDriveTypeW(wide(&drive).as_ptr()) }, 2 | 3 | 6) {
                    f.rows.push((drive.into(), true))
                }
            }
            f.rows = f.rows.into_iter().skip(offset).collect();
        } else if let Ok(files) = std::fs::read_dir(&f.path) {
            let mut all: Vec<(PathBuf, bool)> = files
                .flatten()
                .filter_map(|file| {
                    let ty = file.file_type().ok()?;
                    if ty.is_dir() {
                        Some((file.path(), true))
                    } else if ty.is_file() && file.path().extension()?.eq_ignore_ascii_case("exe") {
                        Some((file.path(), false))
                    } else {
                        None
                    }
                })
                .collect();
            all.sort_by(|a, b| {
                b.1.cmp(&a.1).then_with(|| {
                    let na = a
                        .0
                        .file_name()
                        .unwrap_or(a.0.as_os_str())
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    let nb = b
                        .0
                        .file_name()
                        .unwrap_or(b.0.as_os_str())
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    na.cmp(&nb)
                })
            });
            f.rows = all.into_iter().skip(offset).take(PAGE + 1).collect();
        } else {
            f.error = true
        }
        f.more = f.rows.len() > PAGE;
        f.rows.truncate(PAGE);
        f
    }
    pub fn hit(&self, x: i32, y: i32) -> Item {
        match (x, y) {
            (24..=72, 70..=116) if !self.path.as_os_str().is_empty() => Item::Up,
            (318..=366, 70..=116) if !self.path.as_os_str().is_empty() => Item::Drives,
            (24..=366, 124..=399) if ((y - 124) / 46) < self.rows.len() as i32 => {
                Item::Entry(((y - 124) / 46) as usize)
            }
            (24..=88, 410..=462) if self.offset > 0 => Item::Prev,
            (302..=366, 410..=462) if self.more => Item::Next,
            _ => Item::None,
        }
    }
    pub fn targets(&self) -> Vec<Item> {
        let mut items = vec![Item::Back];
        if !self.path.as_os_str().is_empty() {
            items.extend([Item::Up, Item::Drives]);
        }
        items.extend((0..self.rows.len()).map(Item::Entry));
        if self.offset > 0 {
            items.push(Item::Prev)
        }
        if self.more {
            items.push(Item::Next)
        }
        items
    }
}
impl App {
    pub(super) fn browse(&mut self, item: Item) {
        let dir = &self.v.folder;
        let (path, offset) = match item {
            Item::Browse => {
                let parent = self.v.path.parent().unwrap_or(Path::new(""));
                let mut cur = if self.v.rob() {
                    parent.parent().unwrap_or(parent)
                } else {
                    parent
                };
                while !cur.as_os_str().is_empty() && !cur.is_dir() {
                    cur = cur.parent().unwrap_or(Path::new(""));
                }
                (cur.to_owned(), 0)
            }
            Item::Up => (dir.path.parent().unwrap_or(Path::new("")).to_owned(), 0),
            Item::Drives => (PathBuf::new(), 0),
            Item::Entry(i) => {
                let Some((path, folder)) = dir.rows.get(i) else {
                    return;
                };
                if !folder {
                    match validated(path.clone()) {
                        Ok(path) => self.select(path),
                        Err(_) => self.v.anim.flash_toast("Файл игры недоступен", true),
                    }
                    return;
                }
                (path.clone(), 0)
            }
            Item::Next if dir.more => (dir.path.clone(), dir.offset + PAGE),
            Item::Prev => (dir.path.clone(), dir.offset.saturating_sub(PAGE)),
            _ => return,
        };
        self.v.page(Page::Files);
        self.v.folder = Folder::load(path, offset);
    }
}
#[test]
fn local_picker_only_shows_directories_and_executables() {
    let folder = Folder::load(env::current_exe().unwrap().parent().unwrap().to_owned(), 0);
    assert!(!folder.error);
    assert!(!folder.rows.is_empty());
    assert!(folder.rows.len() <= PAGE);
    for (i, (path, dir)) in folder.rows.iter().enumerate() {
        assert!(*dir || path.extension().unwrap().eq_ignore_ascii_case("exe"));
        assert_eq!(folder.hit(150, 145 + 46 * i as i32), Item::Entry(i));
    }
    assert!(
        Folder::load(PathBuf::new(), 0)
            .rows
            .iter()
            .any(|(path, dir)| *dir && path.is_absolute())
    );
}
