use rtrb::{Consumer, Producer, RingBuffer};

pub struct AudioRingBuffer;

pub type AudioProducer = Producer<[f32; 2]>;
pub type AudioConsumer = Consumer<[f32; 2]>;

impl AudioRingBuffer {
    /// Creates a lock-free ring buffer with the specified capacity in samples.
    /// Typically 48000 * 2 (1 second of stereo audio at 48kHz).
    pub fn create(capacity: usize) -> (AudioProducer, AudioConsumer) {
        Self::with_capacity_frames(capacity / 2)
    }
    pub fn with_capacity_frames(frames: usize) -> (AudioProducer, AudioConsumer) {
        RingBuffer::new(frames)
    }
}

pub fn push_samples(producer: &mut AudioProducer, samples: &[f32]) -> usize {
    let mut written = 0;
    for &pair in samples.as_chunks::<2>().0 {
        if producer.push(pair).is_err() {
            // Buffer full, drop remaining
            break;
        }
        written += 2;
    }
    written
}

/// Helper function to read samples into a destination buffer
pub fn pop_samples(consumer: &mut AudioConsumer, out: &mut [f32]) -> usize {
    let mut read = 0;
    for pair in out.as_chunks_mut::<2>().0 {
        if let Ok(frame) = consumer.pop() {
            pair.copy_from_slice(&frame);
            read += 2;
        } else {
            break;
        }
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ring_buffer() {
        let (mut prod, mut cons) = AudioRingBuffer::create(1024);
        let input = vec![0.5f32; 256];
        let written = push_samples(&mut prod, &input);
        assert_eq!(written, 256);

        let mut output = vec![0.0f32; 256];
        let read = pop_samples(&mut cons, &mut output);
        assert_eq!(read, 256);
        assert_eq!(output[0], 0.5);
    }
}
