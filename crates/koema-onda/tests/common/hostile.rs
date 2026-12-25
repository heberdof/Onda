//! Files that say they are songs and name what is on the network (`ADDRESS` is where), and what the network sees.

/// How many sockets of the network this program has.
pub fn sockets() -> usize {
    let mine: Vec<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter_map(|target| {
            Some(
                target
                    .to_str()?
                    .strip_prefix("socket:[")?
                    .trim_end_matches(']')
                    .to_owned(),
            )
        })
        .collect();
    ["tcp", "tcp6", "udp", "udp6"]
        .iter()
        .filter_map(|kind| std::fs::read_to_string(format!("/proc/self/net/{kind}")).ok())
        .flat_map(|table| {
            let inodes = table
                .lines()
                .skip(1)
                .filter_map(|line| line.split_whitespace().nth(9));
            inodes.map(str::to_owned).collect::<Vec<_>>()
        })
        .filter(|inode| mine.contains(inode))
        .count()
}

/// A QuickTime film that is only the address of another.
pub fn film(address: &str) -> Vec<u8> {
    let sized = |size: usize| u32::try_from(size).unwrap().to_be_bytes();
    let atom = |kind: &str, body: &[u8]| [&sized(body.len() + 8), kind.as_bytes(), body].concat();
    let to = [
        &b"\0\0\0\0url "[..],
        &sized(address.len() + 1),
        address.as_bytes(),
        b"\0",
    ]
    .concat();
    atom("moov", &atom("rmra", &atom("rmda", &atom("rdrf", &to))))
}

pub const SDP: &str =
    "v=0\no=- 0 0 IN IP4 127.0.0.1\ns=x\nc=IN IP4 127.0.0.1\nt=0 0\nm=audio 50999 RTP/AVP 0\n";
pub const ASX: &str = r#"<asx version="3.0"><entry><ref href="ADDRESS/asx.wma"/></entry></asx>"#;
pub const HLS: &str = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4,\nADDRESS/hls.ts\n#EXT-X-ENDLIST\n";
pub const DASH: &str = r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period><AdaptationSet mimeType="audio/mp4"><Representation id="1" bandwidth="1000"><BaseURL>ADDRESS/dash.mp4</BaseURL><SegmentBase indexRange="0-10"/></Representation></AdaptationSet></Period></MPD>"#;
pub const SMOOTH: &str = r#"<?xml version="1.0"?><SmoothStreamingMedia MajorVersion="2" MinorVersion="0" Duration="40000000"><StreamIndex Type="audio" Url="ADDRESS/{bitrate}/{start time}" QualityLevels="1" Chunks="1"><QualityLevel Index="0" Bitrate="1000" FourCC="AACL" SamplingRate="44100" Channels="2" BitsPerSample="16" CodecPrivateData="1210"/><c d="40000000"/></StreamIndex></SmoothStreamingMedia>"#;
