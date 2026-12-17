//! Stereo stream resampler built on Rubato's synchronous sinc resampler.
//!
//! Input is interleaved stereo at the track's sample rate, output is interleaved
//! stereo at the device's sample rate. The decoder worker thread calls this,
//! never the realtime audio callback.

use std::collections::VecDeque;
use std::fmt;

use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

const CHUNK_FRAMES: usize = 1024;

#[derive(Debug)]
pub struct ResampleError(pub String);

impl fmt::Display for ResampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "resampler error: {}", self.0)
    }
}

impl std::error::Error for ResampleError {}

pub struct StreamResampler {
    inner: SincFixedIn<f32>,
    planar: [Vec<f32>; 2],
    filled: usize,
    /// Frames of filter delay to drop from the beginning of the output stream.
    skip: usize,
}

impl StreamResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self, ResampleError> {
        let ratio = out_rate as f64 / in_rate.max(1) as f64;
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.92,
            oversampling_factor: 128,
            interpolation: SincInterpolationType::Linear,
            window: WindowFunction::BlackmanHarris2,
        };
        let inner = SincFixedIn::<f32>::new(ratio, 1.0, params, CHUNK_FRAMES, 2)
            .map_err(|e| ResampleError(e.to_string()))?;
        let skip = inner.output_delay();
        Ok(Self {
            inner,
            planar: [vec![0.0; CHUNK_FRAMES], vec![0.0; CHUNK_FRAMES]],
            filled: 0,
            skip,
        })
    }

    /// Feed interleaved stereo frames, append resampled interleaved stereo to `out`.
    pub fn process(&mut self, stereo: &[f32], out: &mut VecDeque<f32>) -> Result<(), ResampleError> {
        let total_frames = stereo.len() / 2;
        let mut idx = 0;
        while idx < total_frames {
            let take = (total_frames - idx).min(CHUNK_FRAMES - self.filled);
            for f in 0..take {
                self.planar[0][self.filled + f] = stereo[(idx + f) * 2];
                self.planar[1][self.filled + f] = stereo[(idx + f) * 2 + 1];
            }
            self.filled += take;
            idx += take;
            if self.filled == CHUNK_FRAMES {
                let produced = self
                    .inner
                    .process(&self.planar, None)
                    .map_err(|e| ResampleError(e.to_string()))?;
                self.push_output(&produced, out);
                self.filled = 0;
            }
        }
        Ok(())
    }

    /// Flush the remaining partial chunk and the filter tail at end of stream.
    pub fn flush(&mut self, out: &mut VecDeque<f32>) -> Result<(), ResampleError> {
        if self.filled > 0 {
            let partial: [Vec<f32>; 2] = [
                self.planar[0][..self.filled].to_vec(),
                self.planar[1][..self.filled].to_vec(),
            ];
            let produced = self
                .inner
                .process_partial(Some(&partial), None)
                .map_err(|e| ResampleError(e.to_string()))?;
            self.filled = 0;
            self.push_output(&produced, out);
        }
        let tail = self
            .inner
            .process_partial::<Vec<f32>>(None, None)
            .map_err(|e| ResampleError(e.to_string()))?;
        self.push_output(&tail, out);
        Ok(())
    }

    fn push_output(&mut self, planar: &[Vec<f32>], out: &mut VecDeque<f32>) {
        if planar.len() < 2 {
            return;
        }
        let frames = planar[0].len().min(planar[1].len());
        let start = self.skip.min(frames);
        self.skip -= start;
        for f in start..frames {
            out.push_back(planar[0][f]);
            out.push_back(planar[1][f]);
        }
    }
}
