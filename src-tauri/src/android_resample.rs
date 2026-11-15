//! The JNI side of the Android output-stage rate conversion (ADR 0065): Kotlin's `OutputRateConversionSink` (the
//! innermost Media3 sink wrapper, around `DefaultAudioSink`) converts a track the output does not take at its own rate
//! with the shared converter (`player_resample::pcm::PcmConverter`, the same rubato FFT Windows uses). One converter per
//! configured track, used only from Media3's playback thread; the handle is a `Box` Kotlin frees once.
//!
//! `nativeProcess` and `nativeDrain` read and write direct `ByteBuffer`s at the given offsets and never allocate.

#[cfg(target_os = "android")]
mod jni_exports {
    use jni::objects::{JByteBuffer, JClass};
    use jni::sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE};
    use jni::JNIEnv;
    use player_resample::pcm::{Encoding, PcmConverter};

    fn converter<'a>(handle: jlong) -> Option<&'a mut PcmConverter> {
        if handle == 0 {
            return None;
        }
        // SAFETY: the handle came from `nativeCreate` and is used by one thread (Media3's playback thread) until
        // `nativeRelease`.
        Some(unsafe { &mut *(handle as *mut PcmConverter) })
    }

    /// The bytes `[offset, offset + length)` of a direct buffer, or `None` when it is not direct or the range is out of
    /// it.
    fn region<'a>(
        env: &JNIEnv,
        buffer: &JByteBuffer,
        offset: jint,
        length: jint,
    ) -> Option<&'a mut [u8]> {
        let address = env.get_direct_buffer_address(buffer).ok()?;
        let capacity = env.get_direct_buffer_capacity(buffer).ok()?;
        let (offset, length) = (usize::try_from(offset).ok()?, usize::try_from(length).ok()?);
        if offset.checked_add(length)? > capacity {
            return None;
        }
        // SAFETY: a direct buffer of `capacity` bytes at `address`, alive for this call; the range is inside it.
        Some(unsafe { std::slice::from_raw_parts_mut(address.add(offset), length) })
    }

    /// A converter for `encoding` (`AudioFormat.ENCODING_PCM_*`) from `source_rate` to `target_rate`; 0 when the
    /// encoding is not converted or rubato refuses the rates.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeCreate(
        _env: JNIEnv,
        _class: JClass,
        encoding: jint,
        source_rate: jint,
        target_rate: jint,
        channels: jint,
    ) -> jlong {
        let (Some(encoding), Ok(source), Ok(target), Ok(channels)) = (
            Encoding::from_android(encoding),
            u32::try_from(source_rate),
            u32::try_from(target_rate),
            usize::try_from(channels),
        ) else {
            return 0;
        };
        if source == 0 || target == 0 || channels == 0 {
            return 0;
        }
        match PcmConverter::new(encoding, source, target, channels) {
            Ok(converter) => Box::into_raw(Box::new(converter)) as jlong,
            Err(error) => {
                eprintln!("[resample] no converter for {source} -> {target} Hz: {error}");
                0
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeRelease(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) {
        if handle != 0 {
            // SAFETY: the handle came from `nativeCreate`; Kotlin releases it once, after its last use.
            drop(unsafe { Box::from_raw(handle as *mut PcmConverter) });
        }
    }

    /// Convert from `input[in_offset, in_offset + in_length)` into `output[out_offset, out_offset + out_length)`:
    /// `(consumed << 32) | produced` in bytes; 0 for a bad handle or buffer.
    #[allow(clippy::too_many_arguments)]
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeProcess(
        env: JNIEnv,
        _class: JClass,
        handle: jlong,
        input: JByteBuffer,
        in_offset: jint,
        in_length: jint,
        output: JByteBuffer,
        out_offset: jint,
        out_length: jint,
    ) -> jlong {
        let (Some(converter), Some(input), Some(output)) = (
            converter(handle),
            region(&env, &input, in_offset, in_length),
            region(&env, &output, out_offset, out_length),
        ) else {
            return 0;
        };
        let (consumed, produced) = converter.process(input, output);
        ((consumed as jlong) << 32) | produced as jlong
    }

    /// No more input: the tail comes out through `nativeDrain`.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeEnd(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) {
        if let Some(converter) = converter(handle) {
            converter.end();
        }
    }

    /// After `nativeEnd`: the tail into `output[offset, offset + length)`; the bytes produced.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeDrain(
        env: JNIEnv,
        _class: JClass,
        handle: jlong,
        output: JByteBuffer,
        offset: jint,
        length: jint,
    ) -> jint {
        let (Some(converter), Some(output)) =
            (converter(handle), region(&env, &output, offset, length))
        else {
            return 0;
        };
        converter.drain(output) as jint
    }

    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeFinished(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) -> jboolean {
        // A bad handle has nothing more to give.
        if converter(handle).is_none_or(|converter| converter.is_finished()) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeHasPending(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) -> jboolean {
        if converter(handle).is_some_and(|converter| converter.has_pending()) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }

    /// A new stream (flush, seek): the history is dropped and the delay is trimmed again.
    #[no_mangle]
    pub extern "system" fn Java_com_moemusicplayer_mediaindex_OutputRateConverterNative_nativeReset(
        _env: JNIEnv,
        _class: JClass,
        handle: jlong,
    ) {
        if let Some(converter) = converter(handle) {
            converter.reset();
        }
    }
}
