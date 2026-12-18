//! Integration tests for ADR 0126: Major Audio Format Support (WAV, FLAC, MP3, Ogg Vorbis, AAC/M4A).

use std::f32::consts::TAU;

use voxid::engine::audio_edit::{
    AudioExportError, AudioExportFormat, encode_export_audio, encode_wav_f32_stereo,
};
use voxid::file_source::{
    AudioFormat, SUPPORTED_AUDIO_EXTENSIONS, SymphoniaAudioDecoder, is_supported_audio_extension,
};
use voxid::mixer::StereoFrame;

fn make_sine_frames(sample_rate_hz: u32, frames: usize, freq_hz: f32) -> Vec<StereoFrame> {
    (0..frames)
        .map(|i| {
            let phase = TAU * freq_hz * (i as f32) / (sample_rate_hz as f32);
            let l = 0.45 * phase.sin();
            let r = -0.35 * phase.sin();
            [l, r]
        })
        .collect()
}

/// Minimal valid MPEG-1 Layer III (128 kbps, 44.1 kHz, stereo) frame (417 bytes, silent).
fn minimal_mp3_bytes() -> Vec<u8> {
    // Header: 0xFF 0xFB (sync + MPEG1 + Layer III + no CRC), 0x90 (128 kbps + 44100 Hz + no pad), 0x00 (stereo)
    // Frame size = floor(144 * 128000 / 44100) = 417 bytes.
    let mut frame = vec![0u8; 417];
    frame[0] = 0xFF;
    frame[1] = 0xFB;
    frame[2] = 0x90;
    frame[3] = 0x00;
    // Two frames ensure the probe and decoder both see a complete frame boundary.
    let mut out = Vec::with_capacity(417 * 2);
    out.extend_from_slice(&frame);
    out.extend_from_slice(&frame);
    out
}

/// Minimal valid M4A (ISO BMFF) container with a single silent 44.1 kHz stereo AAC-LC frame.
fn minimal_m4a_aac_bytes() -> Vec<u8> {
    fn box_u32(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        out
    }

    // Silent 1024-sample stereo AAC-LC raw_data_block: CPE (001) + element_instance_tag (0000) + common_window (0) + ...
    // Standard 7-byte silent stereo AAC-LC frame: 0x21 0x10 0x04 0x60 0x8C 0x1C 0x00 (or 0x21,0x00,0x49,0x90,0x02,0x19,0x00,0x23,0x80).
    let aac_frame: &[u8] = &[0x21, 0x10, 0x04, 0x60, 0x8C, 0x1C];

    // ftyp box
    let mut ftyp_payload = Vec::new();
    ftyp_payload.extend_from_slice(b"M4A ");
    ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"M4A ");
    ftyp_payload.extend_from_slice(b"mp42");
    ftyp_payload.extend_from_slice(b"isom");
    let ftyp = box_u32(b"ftyp", &ftyp_payload);

    // mvhd (version 0, 96 bytes payload)
    let mut mvhd_payload = vec![0u8; 96];
    mvhd_payload[12..16].copy_from_slice(&44_100u32.to_be_bytes()); // timescale
    mvhd_payload[16..20].copy_from_slice(&1024u32.to_be_bytes()); // duration
    mvhd_payload[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    mvhd_payload[24..26].copy_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    // identity matrix
    mvhd_payload[36..40].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd_payload[52..56].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd_payload[68..72].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    mvhd_payload[92..96].copy_from_slice(&2u32.to_be_bytes()); // next_track_id
    let mvhd = box_u32(b"mvhd", &mvhd_payload);

    // tkhd (version 0, 84 bytes payload)
    let mut tkhd_payload = vec![0u8; 84];
    tkhd_payload[3] = 0x07; // flags: enabled | in_movie | in_preview
    tkhd_payload[12..16].copy_from_slice(&1u32.to_be_bytes()); // track_id = 1
    tkhd_payload[20..24].copy_from_slice(&1024u32.to_be_bytes()); // duration
    tkhd_payload[36..38].copy_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    tkhd_payload[40..44].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    tkhd_payload[56..60].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    tkhd_payload[72..76].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    let tkhd = box_u32(b"tkhd", &tkhd_payload);

    // mdhd (version 0, 24 bytes payload)
    let mut mdhd_payload = vec![0u8; 24];
    mdhd_payload[12..16].copy_from_slice(&44_100u32.to_be_bytes());
    mdhd_payload[16..20].copy_from_slice(&1024u32.to_be_bytes());
    let mdhd = box_u32(b"mdhd", &mdhd_payload);

    // hdlr (soun)
    let mut hdlr_payload = vec![0u8; 25];
    hdlr_payload[8..12].copy_from_slice(b"soun");
    let hdlr = box_u32(b"hdlr", &hdlr_payload);

    // smhd (8 bytes)
    let smhd = box_u32(b"smhd", &[0u8; 8]);
    // dinf -> dref
    let url_box = box_u32(b"url ", &[0, 0, 0, 1]);
    let mut dref_payload = vec![0, 0, 0, 0];
    dref_payload.extend_from_slice(&1u32.to_be_bytes());
    dref_payload.extend_from_slice(&url_box);
    let dref = box_u32(b"dref", &dref_payload);
    let dinf = box_u32(b"dinf", &dref);

    // esds for AAC-LC (AudioSpecificConfig: 0x12 0x10 = AAC-LC, 44100 Hz, 2 ch)
    let esds_payload: Vec<u8> = vec![
        0, 0, 0, 0, // version + flags
        0x03, 0x19, 0x00, 0x01, 0x00, // ES_Descriptor
        0x04, 0x11, 0x40, 0x15, 0x00, 0x00, 0x00, 0x00, 0x01, 0xF4, 0x00, 0x00, 0x01, 0xF4,
        0x00, // DecoderConfigDescriptor (objectTypeIndication = 0x40 MPEG-4 Audio)
        0x05, 0x02, 0x12, 0x10, // DecoderSpecificInfo: AAC-LC 44.1kHz stereo
        0x06, 0x01, 0x02, // SLConfigDescriptor
    ];
    let esds = box_u32(b"esds", &esds_payload);

    // mp4a sample entry (28 bytes + esds)
    let mut mp4a_payload = vec![0u8; 28];
    mp4a_payload[6..8].copy_from_slice(&1u16.to_be_bytes()); // data_ref_index
    mp4a_payload[16..18].copy_from_slice(&2u16.to_be_bytes()); // channelcount = 2
    mp4a_payload[18..20].copy_from_slice(&16u16.to_be_bytes()); // samplesize = 16
    mp4a_payload[24..26].copy_from_slice(&44_100u16.to_be_bytes()); // samplerate integer part
    mp4a_payload.extend_from_slice(&esds);
    let mp4a = box_u32(b"mp4a", &mp4a_payload);

    let mut stsd_payload = vec![0, 0, 0, 0];
    stsd_payload.extend_from_slice(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&mp4a);
    let stsd = box_u32(b"stsd", &stsd_payload);

    // stts: 1 entry, count=1, delta=1024
    let mut stts_payload = vec![0, 0, 0, 0];
    stts_payload.extend_from_slice(&1u32.to_be_bytes());
    stts_payload.extend_from_slice(&1u32.to_be_bytes());
    stts_payload.extend_from_slice(&1024u32.to_be_bytes());
    let stts = box_u32(b"stts", &stts_payload);

    // stsc: 1 entry, first_chunk=1, samples_per_chunk=1, sample_desc_idx=1
    let mut stsc_payload = vec![0, 0, 0, 0];
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    let stsc = box_u32(b"stsc", &stsc_payload);

    // stsz: sample_size=0, sample_count=1, entry_size=aac_frame.len()
    let mut stsz_payload = vec![0, 0, 0, 0];
    stsz_payload.extend_from_slice(&0u32.to_be_bytes());
    stsz_payload.extend_from_slice(&1u32.to_be_bytes());
    stsz_payload.extend_from_slice(&(aac_frame.len() as u32).to_be_bytes());
    let stsz = box_u32(b"stsz", &stsz_payload);

    // Build stco with placeholder offset, compute moov size, then patch stco offset.
    let mut stbl_without_stco = Vec::new();
    stbl_without_stco.extend_from_slice(&stsd);
    stbl_without_stco.extend_from_slice(&stts);
    stbl_without_stco.extend_from_slice(&stsc);
    stbl_without_stco.extend_from_slice(&stsz);

    let stco_dummy = box_u32(b"stco", &[0u8; 12]);
    let mut stbl_payload = stbl_without_stco.clone();
    stbl_payload.extend_from_slice(&stco_dummy);
    let stbl = box_u32(b"stbl", &stbl_payload);

    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd);
    minf_payload.extend_from_slice(&dinf);
    minf_payload.extend_from_slice(&stbl);
    let minf = box_u32(b"minf", &minf_payload);

    let mut mdia_payload = Vec::new();
    mdia_payload.extend_from_slice(&mdhd);
    mdia_payload.extend_from_slice(&hdlr);
    mdia_payload.extend_from_slice(&minf);
    let mdia = box_u32(b"mdia", &mdia_payload);

    let mut trak_payload = Vec::new();
    trak_payload.extend_from_slice(&tkhd);
    trak_payload.extend_from_slice(&mdia);
    let trak = box_u32(b"trak", &trak_payload);

    let mut moov_payload = Vec::new();
    moov_payload.extend_from_slice(&mvhd);
    moov_payload.extend_from_slice(&trak);
    let moov_dummy = box_u32(b"moov", &moov_payload);

    let mdat_data_offset = (ftyp.len() + moov_dummy.len() + 8) as u32;
    let mut stco_payload = vec![0, 0, 0, 0];
    stco_payload.extend_from_slice(&1u32.to_be_bytes());
    stco_payload.extend_from_slice(&mdat_data_offset.to_be_bytes());
    let stco = box_u32(b"stco", &stco_payload);

    let mut stbl_payload = stbl_without_stco;
    stbl_payload.extend_from_slice(&stco);
    let stbl = box_u32(b"stbl", &stbl_payload);
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd);
    minf_payload.extend_from_slice(&dinf);
    minf_payload.extend_from_slice(&stbl);
    let minf = box_u32(b"minf", &minf_payload);
    let mut mdia_payload = Vec::new();
    mdia_payload.extend_from_slice(&mdhd);
    mdia_payload.extend_from_slice(&hdlr);
    mdia_payload.extend_from_slice(&minf);
    let mdia = box_u32(b"mdia", &mdia_payload);
    let mut trak_payload = Vec::new();
    trak_payload.extend_from_slice(&tkhd);
    trak_payload.extend_from_slice(&mdia);
    let trak = box_u32(b"trak", &trak_payload);
    let mut moov_payload = Vec::new();
    moov_payload.extend_from_slice(&mvhd);
    moov_payload.extend_from_slice(&trak);
    let moov = box_u32(b"moov", &moov_payload);
    let mdat = box_u32(b"mdat", aac_frame);

    let mut out = Vec::with_capacity(ftyp.len() + moov.len() + mdat.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&mdat);
    out
}

#[test]
fn adr0126_i1_a1_decodes_major_formats_to_48khz_stereo() {
    let decoder = SymphoniaAudioDecoder;
    let src_44k = make_sine_frames(44_100, 1024, 440.0);

    // 1. WAV (44.1 kHz -> 48 kHz resampled)
    let wav_bytes = encode_wav_f32_stereo(&src_44k, 44_100).unwrap();
    let wav_clip = decoder
        .decode_bytes(&wav_bytes, Some(AudioFormat::Wav))
        .unwrap();
    assert_eq!(wav_clip.sample_rate_hz, 48_000);
    assert!(!wav_clip.frames.is_empty());
    assert!(
        wav_clip
            .frames
            .iter()
            .all(|[l, r]| l.is_finite() && r.is_finite())
    );

    // 2. FLAC (44.1 kHz -> 48 kHz resampled)
    let flac_bytes = encode_export_audio(&src_44k, 44_100, AudioExportFormat::Flac).unwrap();
    let flac_clip = decoder
        .decode_bytes(&flac_bytes, Some(AudioFormat::Flac))
        .unwrap();
    assert_eq!(flac_clip.sample_rate_hz, 48_000);
    assert_eq!(flac_clip.frames.len(), wav_clip.frames.len());
    assert!(
        flac_clip
            .frames
            .iter()
            .all(|[l, r]| l.is_finite() && r.is_finite())
    );

    // 3. MP3 (minimal MPEG-1 Layer III)
    let mp3_bytes = minimal_mp3_bytes();
    let mp3_clip = decoder
        .decode_bytes(&mp3_bytes, Some(AudioFormat::Mp3))
        .unwrap();
    assert_eq!(mp3_clip.sample_rate_hz, 48_000);
    assert!(!mp3_clip.frames.is_empty());
    assert!(
        mp3_clip
            .frames
            .iter()
            .all(|[l, r]| l.is_finite() && r.is_finite())
    );

    // 4. M4A / AAC-LC
    let m4a_bytes = minimal_m4a_aac_bytes();
    let m4a_clip = decoder
        .decode_bytes(&m4a_bytes, Some(AudioFormat::M4a))
        .unwrap();
    assert_eq!(m4a_clip.sample_rate_hz, 48_000);
    assert!(!m4a_clip.frames.is_empty());
    assert!(
        m4a_clip
            .frames
            .iter()
            .all(|[l, r]| l.is_finite() && r.is_finite())
    );
}

#[test]
fn adr0126_i2_corrupt_or_empty_input_returns_err() {
    let decoder = SymphoniaAudioDecoder;

    // Empty slice
    assert!(decoder.decode_bytes(&[], None).is_err());
    assert!(decoder.decode_bytes(&[], Some(AudioFormat::Flac)).is_err());

    // Non-audio bytes
    assert!(
        decoder
            .decode_bytes(b"not an audio file at all", Some(AudioFormat::Mp3))
            .is_err()
    );

    // Corrupt FLAC header
    assert!(
        decoder
            .decode_bytes(b"fLaC\xFF\xFF\xFF\xFFcorrupt", Some(AudioFormat::Flac))
            .is_err()
    );
}

#[test]
fn adr0126_i3_a2_roundtrip_wav_and_flac_deterministic() {
    let decoder = SymphoniaAudioDecoder;
    let src = make_sine_frames(48_000, 2048, 330.0);

    // WAV f32 exact roundtrip
    let wav_bytes = encode_export_audio(&src, 48_000, AudioExportFormat::WavF32).unwrap();
    let wav_decoded = decoder
        .decode_bytes(&wav_bytes, Some(AudioFormat::Wav))
        .unwrap();
    assert_eq!(wav_decoded.sample_rate_hz, 48_000);
    assert_eq!(wav_decoded.frames.len(), src.len());
    for (idx, (a, b)) in src.iter().zip(wav_decoded.frames.iter()).enumerate() {
        assert_eq!(a[0], b[0], "WAV L mismatch at frame {idx}");
        assert_eq!(a[1], b[1], "WAV R mismatch at frame {idx}");
    }

    // FLAC 24-bit lossless roundtrip (quantization step <= 1e-5)
    let flac_bytes = encode_export_audio(&src, 48_000, AudioExportFormat::Flac).unwrap();
    let flac_decoded = decoder
        .decode_bytes(&flac_bytes, Some(AudioFormat::Flac))
        .unwrap();
    assert_eq!(flac_decoded.sample_rate_hz, 48_000);
    assert_eq!(flac_decoded.frames.len(), src.len());
    for (idx, (a, b)) in src.iter().zip(flac_decoded.frames.iter()).enumerate() {
        assert!(
            (a[0] - b[0]).abs() <= 1e-5,
            "FLAC L diff {} at frame {idx}",
            (a[0] - b[0]).abs()
        );
        assert!(
            (a[1] - b[1]).abs() <= 1e-5,
            "FLAC R diff {} at frame {idx}",
            (a[1] - b[1]).abs()
        );
    }
}

#[test]
fn adr0126_i4_a1_supported_extensions_and_format_mapping() {
    for ext in SUPPORTED_AUDIO_EXTENSIONS {
        assert!(
            is_supported_audio_extension(ext),
            "expected `{ext}` to be supported"
        );
        assert!(
            is_supported_audio_extension(&ext.to_ascii_uppercase()),
            "expected uppercase `{ext}` to be supported"
        );
        assert!(
            AudioFormat::from_extension(ext).is_some(),
            "expected `{ext}` to map to AudioFormat"
        );
    }
    assert!(!is_supported_audio_extension("txt"));
    assert!(!is_supported_audio_extension("png"));
    assert_eq!(AudioFormat::from_extension("txt"), None);
}

#[test]
fn adr0126_i5_a2_unsupported_export_format_reports_explicit_error() {
    let src = make_sine_frames(48_000, 128, 440.0);
    for fmt in [
        AudioExportFormat::OggVorbis,
        AudioExportFormat::Mp3,
        AudioExportFormat::M4a,
    ] {
        let err = encode_export_audio(&src, 48_000, fmt).unwrap_err();
        assert!(
            matches!(
                err,
                AudioExportError::UnsupportedExportFormat { format, .. } if format == fmt
            ),
            "unexpected error for {fmt:?}: {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("WAV") && msg.contains("FLAC"),
            "error message should guide fallback to WAV/FLAC: {msg}"
        );
    }
}
