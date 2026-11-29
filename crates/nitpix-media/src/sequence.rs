//! Image sequences as video (R-54, D-95): a directory of images, or a `name_%04d.ext` pattern,
//! played at a frame rate the user sets (24 by default). Each frame is read with the still loader
//! when asked for, at its native bit depth (D-59), and must have the first frame's size and layout.

use std::path::{Path, PathBuf};

use nitpix_core::{Rational, Timestamp};

use crate::info::MediaInfo;
use crate::{DecodedFrame, Error, FrameIndex, Still, is_still_image};

/// Frames per second when the user hasn't set one.
pub(crate) const DEFAULT_RATE: (i64, i64) = (24, 1);

/// Whether `path` names a sequence: a directory, or a file name with a `%d`-style pattern.
#[must_use]
pub fn is_sequence(path: &Path) -> bool {
    path.is_dir() || pattern(path).is_some()
}

/// The prefix, digit count (0 for any) and suffix of a `name_%04d.ext` file name.
fn pattern(path: &Path) -> Option<(String, usize, String)> {
    let name = path.file_name()?.to_str()?;
    let (prefix, rest) = name.split_once('%')?;
    let (width, suffix) = rest.split_once('d')?;
    if !width.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let digits = width.trim_start_matches('0').parse().unwrap_or(0);
    Some((prefix.to_owned(), digits, suffix.to_owned()))
}

/// A file name's frame number, or `None` if the file isn't part of the sequence.
type FrameNumber = Box<dyn Fn(&str) -> Option<u64>>;

/// The files of a sequence in order: by the number in the name, then by name.
pub(crate) fn files(path: &Path) -> Result<Vec<PathBuf>, Error> {
    let open_err = |message: String| Error::Open { path: path.to_owned(), message };
    let (dir, matches): (PathBuf, FrameNumber) = if path.is_dir() {
        (path.to_owned(), Box::new(|name: &str| Some(last_number(name).unwrap_or(0))))
    } else {
        let (prefix, digits, suffix) = pattern(path).ok_or_else(|| open_err("not a sequence".into()))?;
        let dir =
            path.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_owned);
        (
            dir,
            Box::new(move |name: &str| {
                let number = name.strip_prefix(prefix.as_str())?.strip_suffix(suffix.as_str())?;
                let ok = !number.is_empty()
                    && number.chars().all(|c| c.is_ascii_digit())
                    && (digits == 0 || number.len() == digits);
                ok.then(|| number.parse().ok()).flatten()
            }),
        )
    };
    let mut files: Vec<(u64, PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|e| open_err(e.to_string()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_still_image(p))
        .filter_map(|p| Some((matches(p.file_name()?.to_str()?)?, p)))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(open_err("no PNG, TIFF or EXR images in the sequence".into()));
    }
    Ok(files.into_iter().map(|(_, p)| p).collect())
}

/// The last run of digits in a file name, e.g. 12 in `shot_0012.png`.
fn last_number(name: &str) -> Option<u64> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let digits: String =
        stem.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
    digits.parse().ok()
}

/// Numbered still images opened as one video source (D-95).
#[derive(Debug)]
pub struct Sequence {
    files: Vec<PathBuf>,
    info: MediaInfo,
    index: FrameIndex,
    /// The first frame, which sets the size and layout every frame must have.
    first: DecodedFrame,
}

impl Sequence {
    /// Opens a directory or `%d` pattern at `rate` frames per second (24 if `None`).
    ///
    /// # Errors
    ///
    /// [`Error::Open`] when there are no images, the rate is zero or the first image can't be
    /// read.
    pub fn open(path: &Path, rate: Option<Rational>) -> Result<Self, Error> {
        let files = files(path)?;
        let rate = rate.unwrap_or(Rational { num: DEFAULT_RATE.0, den: DEFAULT_RATE.1 });
        let first = Still::open(&files[0])?;
        let time_base = Rational::new(rate.den, rate.num)
            .ok_or_else(|| Error::Open { path: path.to_owned(), message: "the frame rate is zero".into() })?;
        let n = files.len();
        let mut info = first.info().clone();
        path.clone_into(&mut info.path);
        info.file_size = Some(files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum());
        info.container = "sequence".into();
        info.container_long = format!("image sequence, {n} files");
        info.duration_secs = Some(n as f64 / rate.as_f64());
        info.video.avg_frame_rate = Some(rate);
        info.video.r_frame_rate = Some(rate);
        info.video.time_base = time_base;
        info.video.frame_count = n;
        info.video.duration_secs = info.duration_secs;
        // Every frame is a keyframe; pts counts frames.
        let index = FrameIndex::from_decoded((0..).take(n).map(|i| (i, true)).collect(), time_base);
        let mut first = first.frame(0)?;
        first.frame.pts = Timestamp::new(0, time_base);
        first.meta.pts = first.frame.pts;
        Ok(Self { files, info, index, first })
    }

    /// What the source is, as for a video file.
    #[must_use]
    pub const fn info(&self) -> &MediaInfo {
        &self.info
    }

    /// One entry per file; every frame is a keyframe.
    #[must_use]
    pub const fn index(&self) -> &FrameIndex {
        &self.index
    }

    /// Reads frame `number` (file `number` in order).
    ///
    /// # Errors
    ///
    /// [`Error::FrameOutOfRange`], or [`Error::Open`] when the file can't be read or differs from
    /// the first in size or layout.
    pub fn frame(&self, number: usize) -> Result<DecodedFrame, Error> {
        let count = self.files.len();
        let path = self.files.get(number).ok_or(Error::FrameOutOfRange { number, count })?;
        if number == 0 {
            return Ok(self.first.clone());
        }
        let mut frame = Still::open(path)?.frame(0)?;
        let (a, b) = (&self.first.frame, &frame.frame);
        if (a.width, a.height, a.format) != (b.width, b.height, b.format) {
            return Err(Error::Open {
                path: path.clone(),
                message: format!(
                    "{}×{} {} in a sequence of {}×{} {}",
                    b.width, b.height, b.format, a.width, a.height, a.format
                ),
            });
        }
        let pts = Timestamp::new(
            i64::try_from(number).ok().ok_or(Error::FrameOutOfRange { number, count })?,
            self.info.video.time_base,
        );
        frame.frame.pts = pts;
        frame.meta.pts = pts;
        frame.meta.number = number;
        frame.meta.key_frame = true;
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_54_patterns() {
        assert_eq!(pattern(Path::new("dir/shot_%04d.png")), Some(("shot_".into(), 4, ".png".into())));
        assert_eq!(pattern(Path::new("f%d.exr")), Some(("f".into(), 0, ".exr".into())));
        assert_eq!(pattern(Path::new("plain.png")), None);
        assert_eq!(pattern(Path::new("odd%xd.png")), None);
        assert_eq!(last_number("shot_0012.png"), Some(12));
        assert_eq!(last_number("v2_frame10.tif"), Some(10));
        assert_eq!(last_number("still.png"), None);
    }
}
