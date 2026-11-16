use rtrb::{Consumer, Producer, RingBuffer};

pub struct AudioRingBuffer;

pub type AudioProducer = Producer<f32>;
pub type AudioConsumer = Consumer<f32>;

impl AudioRingBuffer {
    /// Creates a lock-free ring buffer with the specified capacity in samples.
    /// Typically 48000 * 2 (1 second of stereo audio at 48kHz).
    pub fn create(capacity: usize) -> (AudioProducer, AudioConsumer) {
        RingBuffer::new(capacity)
    }
}

/// Helper function to write audio slice into producer, dropping oldest or ignoring if full
pub fn push_samples(producer: &mut AudioProducer, samples: &[f32]) -> usize {
    let mut written = 0;
    for &s in samples {
        if producer.push(s).is_err() {
            // Buffer full, drop remaining
            break;
        }
        written += 1;
    }
    written
}

/// Helper function to read samples into a destination buffer
pub fn pop_samples(consumer: &mut AudioConsumer, out: &mut [f32]) -> usize {
    let mut read = 0;
    for sample in out.iter_mut() {
        if let Ok(s) = consumer.pop() {
            *sample = s;
            read += 1;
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
