// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! Media: transceivers, senders and receivers over the engine's RTP stack
//! (SRTP, RTCP reports, NACK, TWCC), and the codec capabilities.
//!
//! There is no capture device and no codec here. The standard surface
//! (`addTransceiver`, `addTrack`, `getTransceivers`, `ontrack`, parameters,
//! capabilities, codec preferences, per-sender / per-receiver stats) works
//! without one; what goes out on a sender is what the program writes through
//! the `Deno.webrtc` extension (encoded frames, packetized here, or finished
//! RTP packets), and what a receiver gets is delivered as RTP packets to a
//! `Deno.webrtc.readRtp()` reader.
//!
//! The engine names transceivers by their index, which a removal (a rollback,
//! or an answer rejecting a stopped transceiver's section) shifts;
//! [`Core::keys`](crate::peer::Core) maps each index to a stable key that
//! JavaScript uses instead.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;

use bytes::Bytes;
use rtci::interceptor::DelayEstimator;
use rtci::interceptor::EcnReaction;
use rtci::interceptor::LossBasedEstimator;
use rtci::interceptor::PacerQueueOverflow;
use rtci::interceptor::Registry;
use rtci::interceptor::ThresholdTimeBase;
use rtci::media_stream::MediaStreamTrack;
use rtci::peer_connection::RTCPeerConnectionBuilder;
use rtci::peer_connection::configuration::BehaviourProfile;
use rtci::peer_connection::configuration::interceptor_registry::DefaultInterceptorHandles;
use rtci::peer_connection::configuration::interceptor_registry::DefaultInterceptorOptions;
use rtci::peer_connection::configuration::interceptor_registry::register_default_interceptors_with_options;
use rtci::peer_connection::configuration::media_engine::MediaEngine;
use rtci::peer_connection::cryptex::RTCRtpHeaderEncryptionPolicy;
use rtci::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use rtci::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtci::rtp::packetizer::Packetizer;
use rtci::rtp_transceiver::RTCRtpTransceiverDirection;
use rtci::rtp_transceiver::RTCRtpTransceiverInit;
use rtci::rtp_transceiver::rtp_sender::RTCRtpCodec;
use rtci::rtp_transceiver::rtp_sender::RTCRtpCodecParameters;
use rtci::rtp_transceiver::rtp_sender::RTCRtpCodingParameters;
use rtci::rtp_transceiver::rtp_sender::RTCRtpEncodingParameters;
use rtci::rtp_transceiver::rtp_sender::RTCRtpHeaderExtensionCapability;
use rtci::rtp_transceiver::rtp_sender::RTCRtpHeaderExtensionEncryption;
use rtci::rtp_transceiver::rtp_sender::RTCRtpHeaderExtensionToNegotiate;
use rtci::rtp_transceiver::rtp_sender::RTCRtpSendParameters;
use rtci::rtp_transceiver::rtp_sender::RtpCodecKind;
use rtci::sansio::Protocol;
use rtci::shared::marshal::Unmarshal;
use serde::Deserialize;
use serde::Serialize;

use crate::error::Error;
use crate::error::ErrorKind;
use crate::peer::Core;

/// The MTU RTP packets are cut to (what browsers use; leaves room for SRTP,
/// UDP, IP and a TURN header), header extensions included: a sender's
/// payloads are smaller by the octets the engine adds
/// (`RTCRtpSender::max_packet_expansion`, RFC 7941 section 4.2.2), and by
/// more once a path reported a smaller MTU ([`rtp_mtu`]).
const RTP_MTU: usize = 1200;

/// The most an SRTP packet adds to the RTP packet it protects: the
/// authentication tag of the largest profile browsers negotiate
/// (AEAD_AES_128_GCM / AEAD_AES_256_GCM, 16 octets; RFC 7714 section 15).
const SRTP_MAX_OVERHEAD: usize = 16;

/// The smallest MTU [`rtp_mtu`] cuts to: a payload of a few hundred octets
/// still packetizes every codec, where a path report below the IPv4 minimum
/// would leave none.
const RTP_MTU_FLOOR: usize = 256;

/// The size a sender's RTP packets are cut to by its packetizer, header
/// included and the engine's extensions left out: [`RTP_MTU`], or what a
/// datagram of `datagram_limit` octets (the path's, once reported) carries
/// once SRTP has its tag, less `expansion`
/// (`RTCRtpSender::max_packet_expansion`), so the RTP packet on the wire,
/// extensions included, stays within both.
fn rtp_mtu(datagram_limit: Option<usize>, expansion: usize) -> usize {
  let mtu = datagram_limit.map_or(RTP_MTU, |limit| {
    RTP_MTU.min(limit.saturating_sub(SRTP_MAX_OVERHEAD))
  });
  mtu.saturating_sub(expansion).max(RTP_MTU_FLOOR)
}

#[inline]
fn is_audio_mime(mime: &str) -> bool {
  mime.len() >= 6 && mime[..6].eq_ignore_ascii_case("audio/")
}

#[inline]
fn is_video_mime(mime: &str) -> bool {
  mime.len() >= 6 && mime[..6].eq_ignore_ascii_case("video/")
}

/// The engine's media configuration: every codec browsers negotiate (Opus,
/// G.722, PCMU/PCMA, VP8, VP9, H.264, AV1, H.265, RTX), the default
/// interceptors (NACK, RTCP sender/receiver reports, TWCC feedback,
/// simulcast header extensions), send-side congestion control (GCC with
/// Trendline + LossBasedBweV2 + L4S Prague over negotiated TWCC / RFC 8888
/// CCFB, recovery probing, and a bounded-drop pacer) preserving rtci's
/// zero-vtable `DefaultMediaChain` fast path whenever possible.
pub fn media_stack() -> Result<(MediaEngine, Registry), Error> {
  let (media_engine, registry, _) = media_stack_with_handles(None)?;
  Ok((media_engine, registry))
}

/// Like [`media_stack`], configured for an explicit `rtci` [`BehaviourProfile`].
pub fn media_stack_for_profile(
  profile: BehaviourProfile,
) -> Result<(MediaEngine, Registry), Error> {
  let (media_engine, registry, _) = media_stack_with_handles(Some(profile))?;
  Ok((media_engine, registry))
}

/// Attaches the host's default interceptor chain (NACK, RTCP reports, TWCC,
/// GCC send-side congestion control, pacer, RFC 8888 CCFB, and standard header
/// extensions) to a caller-configured [`MediaEngine`].
///
/// Useful with [`PeerOptions::media_stack`](crate::PeerOptions::media_stack)
/// when an embedder wants to register an exact codec list without
/// reimplementing the interceptor and congestion-control pipeline.
pub fn media_stack_with_engine(
  media_engine: MediaEngine,
) -> Result<(MediaEngine, Registry), Error> {
  let (media_engine, registry, _) =
    media_stack_from_engine(media_engine, false)?;
  Ok((media_engine, registry))
}

/// [`media_stack`], returning the engine's [`DefaultInterceptorHandles`] so
/// the host can expose live congestion-control telemetry (such as target
/// bitrate) without breaking `rtci`'s `DefaultMediaChain` fast path.
pub(crate) fn media_stack_with_handles(
  profile: Option<BehaviourProfile>,
) -> Result<(MediaEngine, Registry, DefaultInterceptorHandles), Error> {
  let mut media_engine = match profile {
    Some(profile) => MediaEngine::for_profile(profile),
    None => MediaEngine::default(),
  };
  media_engine
    .register_default_codecs()
    .map_err(crate::peer::rtc_err)?;
  media_stack_from_engine(media_engine, profile.is_none())
}

fn media_stack_from_engine(
  mut media_engine: MediaEngine,
  apply_legacy_browser_overrides: bool,
) -> Result<(MediaEngine, Registry, DefaultInterceptorHandles), Error> {
  // The defaults register RFC 4733 telephone events (RFC 7874 section 3),
  // at Opus' clock and at 8 kHz, for RTCDTMFSender: a second registration
  // here would put another format on a payload type the video RTX formats
  // use (RFC 9143 section 9.1.1 refuses one payload type with two
  // configurations in a BUNDLE group).
  // The defaults include the fork's key-frame request interceptor, which
  // delivers inbound PLI and FIR to the application (here, an
  // `EncodedMediaTrack`'s `keyframerequest`): upstream ends them at the
  // chain's terminus.
  // When no explicit `BehaviourProfile` was chosen, apply the browser-form
  // overrides this host has always used (clear audio-level extensions,
  // disabled RTCP SSRC collision rotation for SFUs like LiveKit, unpaced
  // audio, and modern Chrome-grade GCC: Trendline + LossBasedBweV2 + L4S
  // Prague). Note that we intentionally do NOT call `configure_congestion_control`,
  // `.with(Slot::Pacer, ...)`, or `configure_congestion_control_feedback`
  // after `register_default_interceptors_with_options`: doing so would
  // clobber `BehaviourProfile::Chrome` back to legacy Kalman/Draft, drop
  // per-RTP-session handles, and disable rtci's concrete `DefaultMediaChain`
  // fast path.
  let profile = media_engine.behaviour_profile();
  let mut options = DefaultInterceptorOptions::for_profile(profile);
  if apply_legacy_browser_overrides {
    options.audio_level_encryption = RTCRtpHeaderExtensionEncryption::Clear;
    options.rtcp_ssrc_collision_detection = false;
    options.pacer_audio_in_share = false;
    options.gcc_delay_estimator = DelayEstimator::Trendline;
    options.gcc_loss_based_estimator = LossBasedEstimator::LossBasedBweV2;
    options.gcc_ecn_reaction = EcnReaction::L4sPrague;
    options.gcc_threshold_time_base = ThresholdTimeBase::ArrivalCapped;
    options.gcc_one_decrease_per_round_trip = true;
  }
  if profile != BehaviourProfile::StrictRfc {
    // Keep pacer queues bounded with drop + capacity-collapse flush + PLI
    // (`OnPacerDiscard`) rather than draining stale frames over the target,
    // and enable recovery probing after congestion drops.
    options.pacer_queue_overflow = PacerQueueOverflow::Drop;
    options.recovery_probing = true;
  }
  let (registry, handles) = register_default_interceptors_with_options(
    Registry::new(),
    &mut media_engine,
    &options,
  )
  .map_err(crate::peer::rtc_err)?;
  register_header_extensions(&mut media_engine)?;
  Ok((media_engine, registry, handles))
}

/// The packets (and their bytes) a connection's pacer discarded because its
/// queue overflowed or hit its time limit (`RTCPeerConnectionEvent::OnPacerDiscard`).
/// Shared with the connection (`MediaState`), whose `getStats()` adds them to
/// the selected candidate pair's `packetsDiscardedOnSend` / `bytesDiscardedOnSend`.
#[derive(Default, Debug)]
pub struct PacerRefusals {
  packets: AtomicU64,
  bytes: AtomicU64,
}

impl PacerRefusals {
  /// The packets refused so far, and their bytes.
  pub fn get(&self) -> (u64, u64) {
    (
      self.packets.load(Ordering::Relaxed),
      self.bytes.load(Ordering::Relaxed),
    )
  }

  pub(crate) fn add(&self, bytes: usize) {
    self.add_many(1, bytes as u64);
  }

  pub(crate) fn add_many(&self, packets: u64, bytes: u64) {
    self.packets.fetch_add(packets, Ordering::Relaxed);
    self.bytes.fetch_add(bytes, Ordering::Relaxed);
  }
}

/// The RTP header extensions RFC 8834 section 5.2 has a WebRTC endpoint
/// support, on top of the ones the default interceptors register (the
/// simulcast `mid` / `rid` / `repaired-rid` for video, transport-wide
/// congestion control for both): `mid` for audio too (5.2.4, mandatory with
/// BUNDLE), the client-to-mixer audio level (5.2.2, RFC 6464) and the
/// coordination of video orientation (5.2.5), and absolute capture time
/// (abs-capture-time; RTCRtpTransceiver's header extension list starts it
/// "stopped", so an offer carries it only once the application asks, while an
/// answer takes it when offered). Registered after the defaults, so the ids
/// those have stay as they were. A sender writes the audio level and the
/// capture time (`header_extensions.rs`); the engine reads them from
/// received packets as any other extension.
fn register_header_extensions(
  media_engine: &mut MediaEngine,
) -> Result<(), Error> {
  for (uri, kind) in [
    (rtci::sdp::extmap::SDES_MID_URI, RtpCodecKind::Audio),
    (rtci::sdp::extmap::AUDIO_LEVEL_URI, RtpCodecKind::Audio),
    (
      rtci::sdp::extmap::VIDEO_ORIENTATION_URI,
      RtpCodecKind::Video,
    ),
    (
      crate::header_extensions::ABS_CAPTURE_TIME_URI,
      RtpCodecKind::Audio,
    ),
    (
      crate::header_extensions::ABS_CAPTURE_TIME_URI,
      RtpCodecKind::Video,
    ),
  ] {
    media_engine
      .register_header_extension(
        RTCRtpHeaderExtensionCapability {
          uri: uri.to_string(),
        },
        kind,
        None,
      )
      .map_err(crate::peer::rtc_err)?;
  }
  Ok(())
}

pub fn parse_kind(kind: &str) -> Result<RtpCodecKind, Error> {
  match kind {
    "audio" => Ok(RtpCodecKind::Audio),
    "video" => Ok(RtpCodecKind::Video),
    other => Err(Error::new(
      ErrorKind::Type,
      format!("'{other}' is not a valid media kind"),
    )),
  }
}

fn kind_str(kind: RtpCodecKind) -> &'static str {
  match kind {
    RtpCodecKind::Audio => "audio",
    RtpCodecKind::Video => "video",
    _ => "",
  }
}

pub fn parse_direction(
  direction: &str,
) -> Result<RTCRtpTransceiverDirection, Error> {
  match RTCRtpTransceiverDirection::from(direction) {
    RTCRtpTransceiverDirection::Unspecified => Err(Error::new(
      ErrorKind::Type,
      format!("'{direction}' is not a valid RTCRtpTransceiverDirection"),
    )),
    d => Ok(d),
  }
}

fn direction_str(direction: RTCRtpTransceiverDirection) -> Option<String> {
  match direction {
    RTCRtpTransceiverDirection::Unspecified => None,
    d => Some(d.to_string()),
  }
}

/// `RTCRtpCodec` as JavaScript sees it: a dictionary, so a member the codec
/// doesn't have (a video codec's `channels`, an absent fmtp line) is left
/// out rather than `null`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CodecArg {
  pub mime_type: String,
  pub clock_rate: u32,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub channels: Option<u16>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub sdp_fmtp_line: Option<String>,
}

impl CodecArg {
  fn from_codec(codec: &RTCRtpCodec) -> Self {
    let audio = codec.mime_type.to_ascii_lowercase().starts_with("audio/");
    Self {
      mime_type: codec.mime_type.clone(),
      clock_rate: codec.clock_rate,
      // An audio codec without a channel count is mono (RFC 4566's
      // default for the rtpmap encoding parameters).
      channels: if codec.channels > 0 {
        Some(codec.channels)
      } else {
        audio.then_some(1)
      },
      sdp_fmtp_line: (!codec.sdp_fmtp_line.is_empty())
        .then(|| codec.sdp_fmtp_line.clone()),
    }
  }

  fn to_codec(&self) -> RTCRtpCodec {
    let audio = self.mime_type.to_ascii_lowercase().starts_with("audio/");
    RTCRtpCodec {
      mime_type: self.mime_type.clone(),
      clock_rate: self.clock_rate,
      // A mono audio codec is the engine's 0 (no encoding parameter in its
      // rtpmap), the reverse of `from_codec`: the engine matches a codec
      // dictionary's channels exactly (W3C webrtc "codec dictionary
      // match"), so `channels: 1`, which getCapabilities() and
      // getParameters() report for PCMU, PCMA, G722, CN and
      // telephone-event, would match none of its codecs.
      channels: match self.channels {
        Some(1) if audio => 0,
        channels => channels.unwrap_or(0),
      },
      sdp_fmtp_line: self.sdp_fmtp_line.clone().unwrap_or_default(),
      rtcp_feedback: vec![],
    }
  }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
  pub(crate) codecs: Vec<CodecArg>,
  header_extensions: Vec<HeaderExtensionCapability>,
}

#[derive(Serialize)]
pub struct HeaderExtensionCapability {
  uri: String,
}

/// `RTCRtpSender.getCapabilities(kind)` / `RTCRtpReceiver.getCapabilities`:
/// what the media stack offers, read from the offer of a connection that is
/// never used for anything else (the engine's codec lists are internal).
/// RTX is listed once, without the `apt` that ties each RTX payload type to
/// its primary, as browsers list it.
pub fn capabilities(
  kind: &str,
  _sender: bool,
) -> Result<Option<Capabilities>, Error> {
  let Ok(kind_enum) = parse_kind(kind) else {
    return Ok(None);
  };
  let (media_engine, registry) = media_stack()?;
  let mut pc = RTCPeerConnectionBuilder::new()
    .with_media_engine(media_engine)
    .with_interceptor_registry(registry)
    .build(Instant::now())
    .map_err(crate::peer::rtc_err)?;
  let index = pc
    .add_transceiver_from_kind(
      kind_enum,
      Some(
        RTCRtpTransceiverInit::sendrecv()
          .with_send_encodings(vec![RTCRtpEncodingParameters::default()]),
      ),
    )
    .map_err(crate::peer::rtc_err)?;
  let offer = pc.create_offer(None).map_err(crate::peer::rtc_err)?;
  // The codecs come from the engine's registry (its own
  // `RTCRtpSender.getCapabilities`, W3C webrtc-pc 5.2: what this side can
  // send and receive), not read back from an offer. rtci 0.2.0 wrote every
  // H.264 High format of an offer with level 5.0's fmtp line, so an offer
  // read back merged them (WPT `protocol/codecs-filtered-by-direction`);
  // since 0.2.1 each payload type carries its own fmtp (rtci jsep-83), and
  // the registry stays the direct source. The offer gives the header
  // extensions.
  let registered = pc
    .rtp_sender(index.into())
    .and_then(|sender| sender.get_capabilities(kind_enum));
  let _ = pc.close();
  let mut caps = capabilities_from_sdp(kind, &offer.sdp);
  if let Some(registered) = registered {
    caps.codecs = codecs_from_registry(&registered.codecs);
  }
  Ok(Some(caps))
}

/// The engine's registered codecs as `getCapabilities()` lists them, each
/// once: RTX without the `apt` that ties it to one primary (the engine's
/// list already has none), every other format with its parameters, as
/// [`capabilities_from_sdp`] lists them.
fn codecs_from_registry(codecs: &[RTCRtpCodec]) -> Vec<CodecArg> {
  let mut out: Vec<CodecArg> = Vec::new();
  for codec in codecs {
    let mut arg = CodecArg::from_codec(codec);
    if arg.mime_type.to_ascii_lowercase().ends_with("/rtx") {
      arg.sdp_fmtp_line = None;
    }
    let duplicate = out.iter().any(|c| {
      c.mime_type.eq_ignore_ascii_case(&arg.mime_type)
        && c.clock_rate == arg.clock_rate
        && c.channels == arg.channels
        && c.sdp_fmtp_line == arg.sdp_fmtp_line
    });
    if !duplicate {
      out.push(arg);
    }
  }
  out
}

/// The codecs (`a=rtpmap` + `a=fmtp`) and header extensions (`a=extmap`)
/// of an SDP's media sections of `kind`.
pub fn capabilities_from_sdp(kind: &str, sdp: &str) -> Capabilities {
  let mut codecs: Vec<(String, CodecArg)> = Vec::new();
  let mut fmtp: HashMap<String, String> = HashMap::new();
  let mut header_extensions: Vec<(u16, HeaderExtensionCapability)> = Vec::new();
  let mut in_kind = false;
  for line in sdp.lines() {
    let line = line.trim_end();
    if let Some(m) = line.strip_prefix("m=") {
      in_kind = m.split_ascii_whitespace().next() == Some(kind);
      continue;
    }
    if !in_kind {
      continue;
    }
    if let Some(value) = line.strip_prefix("a=rtpmap:") {
      let Some((pt, rest)) = value.split_once(' ') else {
        continue;
      };
      let mut parts = rest.split('/');
      let name = parts.next().unwrap_or_default();
      let clock_rate = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
      let channels = parts
        .next()
        .and_then(|c| c.parse().ok())
        .or((kind == "audio").then_some(1));
      codecs.push((
        pt.to_string(),
        CodecArg {
          mime_type: format!("{kind}/{name}"),
          clock_rate,
          channels,
          sdp_fmtp_line: None,
        },
      ));
    } else if let Some(value) = line.strip_prefix("a=fmtp:") {
      if let Some((pt, params)) = value.split_once(' ') {
        fmtp.insert(pt.to_string(), params.to_string());
      }
    } else if let Some(value) = line.strip_prefix("a=extmap:")
      && let Some(uri) = extmap_uri(value)
    {
      // By id: the engine writes the lines in no particular order.
      let id = value
        .split(|c: char| c == '/' || c.is_ascii_whitespace())
        .next()
        .and_then(|id| id.parse::<u16>().ok())
        .unwrap_or(u16::MAX);
      header_extensions.push((
        id,
        HeaderExtensionCapability {
          uri: uri.to_string(),
        },
      ));
    }
  }
  header_extensions.sort_by_key(|(id, _)| *id);
  // An extension offered both in the clear and encrypted (RFC 6904) is one
  // capability.
  let mut unique: Vec<HeaderExtensionCapability> = Vec::new();
  for (_, h) in header_extensions {
    if !unique.iter().any(|u| u.uri == h.uri) {
      unique.push(h);
    }
  }
  let header_extensions = unique;
  let mut out: Vec<CodecArg> = Vec::new();
  for (pt, mut codec) in codecs {
    // RTX is listed without the `apt` that ties its payload type to one
    // primary. Every other format keeps its parameters, an audio RED's
    // redundancy list (`111/111`) included, as browsers list it and as the
    // engine registered it: setCodecPreferences() matches them exactly.
    if !codec.mime_type.to_ascii_lowercase().ends_with("/rtx") {
      codec.sdp_fmtp_line = fmtp.get(&pt).cloned();
    }
    let duplicate = out.iter().any(|c| {
      c.mime_type.eq_ignore_ascii_case(&codec.mime_type)
        && c.clock_rate == codec.clock_rate
        && c.channels == codec.channels
        && c.sdp_fmtp_line == codec.sdp_fmtp_line
    });
    if !duplicate {
      out.push(codec);
    }
  }
  Capabilities {
    codecs: out,
    header_extensions,
  }
}

/// The RFC 6904 URI that marks an `a=extmap` line as the encrypted form of
/// the extension it names next.
const ENCRYPT_URI: &str = "urn:ietf:params:rtp-hdrext:encrypt";

/// The extension URI of an `a=extmap` value (`<id>[/<direction>] <uri>
/// [attributes]`); of the encrypted form (`<id>
/// urn:ietf:params:rtp-hdrext:encrypt <uri> [attributes]`, RFC 6904 section
/// 4, which rtci 0.2 offers for the audio level extensions beside the clear
/// one), the URI it encrypts.
pub(crate) fn extmap_uri(value: &str) -> Option<&str> {
  let mut tokens = value.split_ascii_whitespace().skip(1);
  match tokens.next()? {
    ENCRYPT_URI => tokens.next(),
    uri => Some(uri),
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackArg {
  pub id: String,
  pub label: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EncodingArg {
  #[serde(default)]
  pub rid: Option<String>,
  #[serde(default = "yes")]
  pub active: bool,
}

fn yes() -> bool {
  true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransceiverArg {
  pub kind: String,
  pub track: Option<TrackArg>,
  pub direction: String,
  pub streams: Vec<String>,
  pub send_encodings: Vec<EncodingArg>,
  /// The `Deno.webrtc.EncodedMediaTrack` codec, which becomes the sender's
  /// preferred codec.
  pub codec: Option<CodecArg>,
  /// `addTrack` made the transceiver (not `addTransceiver`): a remote
  /// offer's new media section of the same kind may take it.
  #[serde(default)]
  pub add_track: bool,
}

/// The stream ids of a sender's `a=msid` lines: the `MediaStream`s it is in,
/// or `-` for none (RFC 9429 section 5.2.1).
fn msid_streams(streams: Vec<String>) -> Vec<String> {
  if streams.is_empty() {
    vec!["-".to_string()]
  } else {
    streams
  }
}

/// One m-section of the remote description, by mid.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSection {
  /// The remote side's direction attribute (`sendrecv` / `sendonly` /
  /// `recvonly` / `inactive`).
  pub direction: String,
  /// The `a=msid` stream ids (`-` dropped).
  pub streams: Vec<String>,
  /// Port 0 without `a=bundle-only`: the section was rejected.
  pub rejected: bool,
  pub kind: String,
  /// The layers of the section's `a=simulcast` `recv` list (RFC 8853): the
  /// first of each layer's alternatives, without the paused marker `~`,
  /// each once, in the list's order.
  pub simulcast_recv: Vec<String>,
}

/// A transceiver as JavaScript reconciles it after every operation.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransceiverInfo {
  pub key: u32,
  pub kind: String,
  pub mid: Option<String>,
  pub direction: Option<String>,
  pub current_direction: Option<String>,
  pub remote: Option<RemoteSection>,
}

/// The id of the stream a remote track with no `a=msid` is in.
const DEFAULT_STREAM_ID: &str = "default";

/// The m-sections of an SDP, keyed by mid.
pub fn sections(sdp: &str) -> HashMap<String, RemoteSection> {
  let mut out = HashMap::new();
  let mut current: Option<(Option<String>, RemoteSection)> = None;
  // Whether the current section has an `a=msid` line at all.
  let mut has_msid = false;
  let mut flush = |current: &mut Option<(Option<String>, RemoteSection)>,
                   has_msid: bool| {
    if let Some((Some(mid), mut section)) = current.take() {
      // A media section with no `a=msid` at all (an endpoint that predates
      // it): its track is in one default stream (RFC 9429 section 5.10; the
      // id `-` means "no stream" and stays none).
      if !has_msid && (section.kind == "audio" || section.kind == "video") {
        section.streams.push(DEFAULT_STREAM_ID.to_string());
      }
      out.insert(mid, section);
    }
  };
  for line in sdp.lines() {
    let line = line.trim_end();
    if let Some(m) = line.strip_prefix("m=") {
      flush(&mut current, has_msid);
      has_msid = false;
      let mut fields = m.split_ascii_whitespace();
      let kind = fields.next().unwrap_or_default().to_string();
      let port = fields.next().unwrap_or_default();
      current = Some((
        None,
        RemoteSection {
          direction: "sendrecv".to_string(),
          streams: vec![],
          rejected: port == "0",
          kind,
          simulcast_recv: vec![],
        },
      ));
      continue;
    }
    let Some((mid, section)) = current.as_mut() else {
      continue;
    };
    let Some(attr) = line.strip_prefix("a=") else {
      continue;
    };
    if let Some(value) = attr.strip_prefix("mid:") {
      *mid = Some(value.trim().to_string());
    } else if let Some(value) = attr.strip_prefix("msid:") {
      has_msid = true;
      if let Some(stream) = value.split_ascii_whitespace().next()
        && stream != "-"
        && !section.streams.iter().any(|s| s == stream)
      {
        section.streams.push(stream.to_string());
      }
    } else if let Some(value) = attr.strip_prefix("simulcast:") {
      section.simulcast_recv = simulcast_recv_layers(value);
    } else if matches!(attr, "sendrecv" | "sendonly" | "recvonly" | "inactive")
    {
      section.direction = attr.to_string();
    } else if attr == "bundle-only" {
      // RFC 8843 section 6 / RFC 9429 section 5.10: port zero with
      // `a=bundle-only` is a section reached through its BUNDLE group, not a
      // rejected one.
      section.rejected = false;
    }
  }
  flush(&mut current, has_msid);
  out
}

/// The layers of an `a=simulcast` value's `recv` list (`send 1;2 recv
/// a,b;~c`): the first alternative of each, `~` dropped, each once.
fn simulcast_recv_layers(value: &str) -> Vec<String> {
  let mut out: Vec<String> = Vec::new();
  let mut fields = value.split_ascii_whitespace();
  while let (Some(direction), Some(list)) = (fields.next(), fields.next()) {
    if !direction.eq_ignore_ascii_case("recv") {
      continue;
    }
    for layer in list.split(';') {
      let first = layer.split(',').next().unwrap_or_default();
      let rid = first.strip_prefix('~').unwrap_or(first);
      if !rid.is_empty() && !out.iter().any(|r| r == rid) {
        out.push(rid.to_string());
      }
    }
  }
  out
}

/// The codec preferences an `EncodedMediaTrack` gives its transceiver: its
/// codec, then (for audio) the telephone-event formats `RTCDTMFSender`
/// needs, and (for video) retransmission, which a preference list leaves out
/// unless it lists it (W3C `setCodecPreferences`). The engine offers no FEC
/// format by default, and a preference it doesn't offer is refused.
pub fn track_preferences(codec: &CodecArg) -> Vec<CodecArg> {
  let mut out = vec![codec.clone()];
  if codec.mime_type.to_ascii_lowercase().starts_with("video/") {
    out.push(CodecArg {
      mime_type: "video/rtx".to_string(),
      clock_rate: 90000,
      channels: None,
      sdp_fmtp_line: None,
    });
  }
  if codec.mime_type.to_ascii_lowercase().starts_with("audio/") {
    for clock_rate in [48000, 8000] {
      out.push(CodecArg {
        mime_type: "audio/telephone-event".to_string(),
        clock_rate,
        channels: None,
        sdp_fmtp_line: Some("0-15".to_string()),
      });
    }
  }
  out
}

/// What a sender's frames are cut into RTP packets with, per SSRC.
pub struct SenderPacketizer {
  ssrc: u32,
  payload_type: u8,
  mime_type: String,
  clock_rate: u32,
  /// The next frame's RTP timestamp.
  timestamp: u32,
  /// The size the packetizer cuts to ([`rtp_mtu`]).
  mtu: usize,
  /// The packetizer's sequence numbers, kept when only the size changes,
  /// so the SSRC's sequence goes on.
  sequencer: Box<dyn rtci::rtp::sequence::Sequencer>,
  packetizer: Box<dyn Packetizer>,
}

/// What an encoded frame's metadata names about its sender.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SenderFrameInfo {
  pub synchronization_source: u32,
  pub payload_type: u8,
  pub mime_type: String,
  pub rtp_timestamp: u32,
}

/// A fake capture device's frame, for an encoded transform.
///
/// `P` is how the frame's bytes are held ([`crate::Payload`] from the
/// engine); see [`FakeFrame::map_payload`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeFrame<P = crate::peer::Payload> {
  pub data: P,
  pub duration_ms: f64,
  pub key_frame: bool,
  pub width_height: Option<(u16, u16)>,
  pub info: SenderFrameInfo,
  /// The RFC 6464 level (-dBov) measured from the frame's PCM, as the sender
  /// writes it in the audio level header extension
  /// (`header_extensions::audio_level`); `None` where the PCM isn't at hand
  /// (and for video).
  pub audio_level: Option<u8>,
}

impl<P> FakeFrame<P> {
  /// The same frame with its bytes converted by `f`.
  pub fn map_payload<Q>(self, f: impl FnOnce(P) -> Q) -> FakeFrame<Q> {
    FakeFrame {
      data: f(self.data),
      duration_ms: self.duration_ms,
      key_frame: self.key_frame,
      width_height: self.width_height,
      info: self.info,
      audio_level: self.audio_level,
    }
  }
}

/// Whether an encoded video frame is a key frame (audio frames are not
/// typed): from its bitstream.
pub fn is_key_frame(mime_type: &str, data: &[u8]) -> bool {
  if mime_type.eq_ignore_ascii_case("video/vp8") {
    // RFC 6386 9.1: bit 0 of the frame tag is 0 on a key frame.
    return data.first().is_some_and(|b| b & 1 == 0);
  }
  if mime_type.eq_ignore_ascii_case("video/vp9") {
    // VP9 uncompressed header: frame_marker (2), profile (2, a reserved
    // zero bit for profile 3), show_existing_frame, then frame_type (0 =
    // key).
    return data.first().is_some_and(|b| {
      let profile = ((b >> 5) & 1) | (((b >> 4) & 1) << 1);
      let shift = if profile == 3 { 1 } else { 0 };
      (b >> (3 - shift)) & 1 == 0 && (b >> (2 - shift)) & 1 == 0
    });
  }
  if mime_type.eq_ignore_ascii_case("video/h264") {
    return crate::media_sink::annex_b_nal_units(data)
      .any(|n| n.first().is_some_and(|b| b & 0x1f == 5));
  }
  if mime_type.eq_ignore_ascii_case("video/h265") {
    return crate::media_sink::annex_b_nal_units(data).any(|n| {
      n.first()
        .is_some_and(|b| (16..=23).contains(&((b >> 1) & 0x3f)))
    });
  }
  if mime_type.eq_ignore_ascii_case("video/av1") {
    // A sequence header OBU (type 1) starts every key frame's temporal
    // unit.
    return data.iter().take(16).any(|b| (b >> 3) & 0xf == 1);
  }
  false
}

/// A key frame's size, where its bitstream says it simply (VP8).
pub fn frame_size(mime_type: &str, data: &[u8]) -> Option<(u16, u16)> {
  if !mime_type.eq_ignore_ascii_case("video/vp8")
    || data.len() < 10
    || data[0] & 1 != 0
    || data[3..6] != [0x9d, 0x01, 0x2a]
  {
    return None;
  }
  let w = u16::from_le_bytes([data[6], data[7]]) & 0x3fff;
  let h = u16::from_le_bytes([data[8], data[9]]) & 0x3fff;
  Some((w, h))
}

/// A format no encoder produces frames in: one that repairs or protects
/// another's packets (RTX, RED, ULPFEC, FlexFEC; the engine's
/// `is_repair_codec`), comfort noise or telephone events.
fn is_auxiliary_mime(mime: &str) -> bool {
  let subtype = mime.split_once('/').map_or(mime, |(_, s)| s);
  subtype.eq_ignore_ascii_case("rtx")
    || subtype.eq_ignore_ascii_case("ulpfec")
    || subtype.eq_ignore_ascii_case("red")
    || subtype.eq_ignore_ascii_case("cn")
    || subtype.eq_ignore_ascii_case("telephone-event")
    || (subtype.len() >= 7 && subtype[..7].eq_ignore_ascii_case("flexfec"))
}

/// One parameter of an `a=fmtp` line (`name=value;...`), lowercased.
fn fmtp_param(fmtp: &str, name: &str) -> Option<String> {
  fmtp.split(';').find_map(|p| {
    let (k, v) = p.split_once('=')?;
    k.trim()
      .eq_ignore_ascii_case(name)
      .then(|| v.trim().to_ascii_lowercase())
  })
}

/// The negotiated format that is `wanted`: same name, clock rate and
/// channels, the one with the same `a=fmtp` first, else any whose
/// parameters describe the same bitstream (H.264's packetization mode,
/// VP9's profile; the rest, such as a level, the receiver's limit).
fn negotiated_format<'a>(
  codecs: &'a [RTCRtpCodecParameters],
  wanted: &RTCRtpCodec,
) -> Option<&'a RTCRtpCodecParameters> {
  let same = |c: &&RTCRtpCodecParameters| {
    !is_auxiliary_mime(&c.rtp_codec.mime_type)
      && c
        .rtp_codec
        .mime_type
        .eq_ignore_ascii_case(&wanted.mime_type)
      && c.rtp_codec.clock_rate == wanted.clock_rate
      && c.rtp_codec.channels == wanted.channels
  };
  let bitstream: &[(&str, &str)] =
    if wanted.mime_type.eq_ignore_ascii_case("video/h264")
      || wanted.mime_type.eq_ignore_ascii_case("video/h265")
    {
      &[("packetization-mode", "0")]
    } else if wanted.mime_type.eq_ignore_ascii_case("video/vp9") {
      &[("profile-id", "0")]
    } else if wanted.mime_type.eq_ignore_ascii_case("video/av1") {
      &[("profile", "0")]
    } else {
      &[]
    };
  codecs
    .iter()
    .filter(same)
    .find(|c| c.rtp_codec.sdp_fmtp_line.trim() == wanted.sdp_fmtp_line.trim())
    .or_else(|| {
      codecs.iter().filter(same).find(|c| {
        bitstream.iter().all(|(name, default)| {
          fmtp_param(&c.rtp_codec.sdp_fmtp_line, name)
            .unwrap_or_else(|| default.to_string())
            == fmtp_param(&wanted.sdp_fmtp_line, name)
              .unwrap_or_else(|| default.to_string())
        })
      })
    })
}

pub(crate) fn sending_codec(
  params: &RTCRtpSendParameters,
  track_codec: Option<&CodecArg>,
) -> Option<RTCRtpCodecParameters> {
  let codecs = &params.rtp_parameters.codecs;
  if let Some(track) = track_codec {
    return negotiated_format(codecs, &track.to_codec()).cloned();
  }
  let named = params
    .encodings
    .first()
    .map(|e| &e.codec)
    .filter(|c| !c.mime_type.is_empty());
  match named {
    Some(codec) => negotiated_format(codecs, codec).cloned(),
    None => codecs
      .iter()
      .find(|c| !is_auxiliary_mime(&c.rtp_codec.mime_type))
      .cloned(),
  }
}

fn payloader_for(
  mime: &str,
) -> Option<Box<dyn rtci::rtp::packetizer::Payloader>> {
  use rtci::rtp::codec;
  let mime = mime.to_ascii_lowercase();
  Some(match mime.as_str() {
    "audio/opus" => Box::<codec::opus::OpusPayloader>::default(),
    "audio/g722" | "audio/pcmu" | "audio/pcma" => {
      Box::<codec::g7xx::G7xxPayloader>::default()
    }
    "video/vp8" => Box::<codec::vp8::Vp8Payloader>::default(),
    "video/vp9" => Box::<codec::vp9::Vp9Payloader>::default(),
    "video/h264" => Box::<codec::h264::H264Payloader>::default(),
    "video/h265" => Box::<codec::h265::HevcPayloader>::default(),
    "video/av1" => Box::<codec::av1::Av1Payloader>::default(),
    _ => return None,
  })
}

/// RTP packets in, per transceiver key, while a reader wants them.
#[derive(Default)]
pub struct MediaState {
  /// Engine transceiver index -> stable key.
  pub keys: Vec<u32>,
  pub next_key: u32,
  /// Kinds of the transceivers, by key.
  pub kinds: HashMap<u32, RtpCodecKind>,
  /// Engine track id -> transceiver key (receivers' and senders' tracks).
  pub track_keys: HashMap<String, u32>,
  /// Keys whose receiver's RTP is read from JavaScript.
  pub reading: std::collections::HashSet<u32>,
  /// Keys whose sender's track is `null` or that a `setParameters` made
  /// inactive: what is written to them is dropped.
  pub paused: std::collections::HashSet<u32>,
  pub packetizers: HashMap<u32, SenderPacketizer>,
  /// The codec of the `EncodedMediaTrack` each sender is fed by, which the
  /// bytes of its `writeFrame` / `writeRtp` are in ([`sending_codec`]).
  pub track_codecs: HashMap<u32, CodecArg>,
  /// Keys whose receiver delivered its first packet (`unmute` was sent).
  pub flowing: std::collections::HashSet<u32>,
  /// The generation JavaScript gave each receiver's last mute
  /// (`op_webrtc_receiver_muted`); a `trackunmute` carries it, so one
  /// queued before a newer mute is told apart.
  pub unmute_generation: HashMap<u32, u32>,
  /// RFC 4733 state per sender: the next sequence number and timestamp.
  pub dtmf: HashMap<u32, (u16, u32)>,
  /// The SSRCs and CSRCs each receiver got packets from, for
  /// `getSynchronizationSources()` / `getContributingSources()`.
  pub sources: HashMap<u32, Vec<Source>>,
  /// Where each sender fed by a fake capture device is in its clip.
  pub fake: HashMap<u32, crate::fake_media::Cursor>,
  /// The encoded video frames each outbound RTP stream (by SSRC) took and
  /// sent, which the engine counts only when told (webrtc-stats encoder
  /// members: the encoder is upstream of the sender here).
  pub sent_video: HashMap<u32, SentVideo>,
  /// The complete video frames each inbound RTP stream (by SSRC) brought.
  pub received_video: HashMap<u32, ReceivedVideo>,
  /// What this connection's pacer discarded (`OnPacerDiscard`).
  pub pacer_refusals: Arc<PacerRefusals>,
  /// Last time a pacer discard warning was logged (rate-limited).
  pub pacer_discard_logged_at: Option<Instant>,
  /// Handles to the engine's congestion controller and circuit breaker
  /// when using the host's default interceptor chain.
  pub interceptor_handles: Option<DefaultInterceptorHandles>,
  /// When each inbound stream (by SSRC) last asked its sender for a key
  /// frame after a loss ([`KEY_FRAME_REQUEST_INTERVAL`]).
  pub loss_key_frame_requests: HashMap<u32, Instant>,
  /// The largest datagram (UDP payload) the connection's path carries, the
  /// smallest the engine reported (`OnPathMtuExceeded`); `None` until a
  /// report. Senders' packets are cut for it ([`rtp_mtu`]).
  pub path_datagram_limit: Option<usize>,
}

impl MediaState {
  /// A path carries datagrams of at most `max_datagram` octets: never
  /// raised (RFC 8201 section 4), as the engine's own estimate.
  pub(crate) fn limit_datagrams(&mut self, max_datagram: usize) {
    self.path_datagram_limit = Some(
      self
        .path_datagram_limit
        .map_or(max_datagram, |limit| limit.min(max_datagram)),
    );
  }
}

/// How often a receiver whose stream lost a frame asks the sender for a key
/// frame again while no key frame came: once per SSRC per this interval, as
/// libwebrtc paces its repeated requests. Each delta frame after the loss
/// would otherwise send one.
pub const KEY_FRAME_REQUEST_INTERVAL: std::time::Duration =
  std::time::Duration::from_millis(500);

/// What an outbound video stream's frames were, as they reached its sender:
/// encoded frames, from a fake capture device's clip, an
/// `EncodedMediaTrack` or an encoded transform. Only what the frames
/// themselves show is counted (their number, key frames from the bitstream,
/// their coded size, their byte size); the encoder's own measures (QP,
/// encode time, quality limitation) are not known here and stay absent.
#[derive(Debug, Default)]
pub struct SentVideo {
  pub frames_encoded: u32,
  pub key_frames_encoded: u32,
  pub frames_sent: u32,
  pub huge_frames_sent: u32,
  /// Bytes of the frames sent, for their average size.
  pub bytes_sent: u64,
  /// The coded size of the last frame that named one.
  pub size: Option<(u32, u32)>,
  /// When each frame of the last second reached the sender.
  pub recent: std::collections::VecDeque<Instant>,
}

/// webrtc-stats `hugeFramesSent`: a frame at least 2.5 times the average
/// size of the frames sent before it.
const HUGE_FRAME_FACTOR: f64 = 2.5;

impl SentVideo {
  /// Frames that reached the sender in the second up to `now`
  /// (`framesPerSecond`).
  pub fn frames_per_second(&mut self, now: Instant) -> f64 {
    while self.recent.front().is_some_and(|t| {
      now.saturating_duration_since(*t) > std::time::Duration::from_secs(1)
    }) {
      self.recent.pop_front();
    }
    self.recent.len() as f64
  }

  /// One encoded frame reached the sender at `now`; `sent` when its packets
  /// went out.
  pub(crate) fn frame(
    &mut self,
    mime_type: &str,
    data: &[u8],
    sent: bool,
    now: Instant,
  ) {
    self.frames_encoded = self.frames_encoded.saturating_add(1);
    let key = is_key_frame(mime_type, data);
    if key {
      self.key_frames_encoded = self.key_frames_encoded.saturating_add(1);
    }
    if (key || self.size.is_none())
      && let Some(size) = crate::media_sink::frame_coded_size(mime_type, data)
    {
      self.size = Some(size);
    }
    self.recent.push_back(now);
    self.frames_per_second(now);
    if !sent {
      return;
    }
    if self.frames_sent > 0 {
      let average = self.bytes_sent as f64 / self.frames_sent as f64;
      if data.len() as f64 >= HUGE_FRAME_FACTOR * average {
        self.huge_frames_sent = self.huge_frames_sent.saturating_add(1);
      }
    }
    self.frames_sent = self.frames_sent.saturating_add(1);
    self.bytes_sent = self.bytes_sent.saturating_add(data.len() as u64);
  }

  fn update(&mut self, now: Instant) -> rtci::statistics::EncoderStatsUpdate {
    rtci::statistics::EncoderStatsUpdate {
      frames_encoded: Some(self.frames_encoded),
      key_frames_encoded: Some(self.key_frames_encoded),
      frames_sent: Some(self.frames_sent),
      huge_frames_sent: Some(self.huge_frames_sent),
      frame_width: self.size.map(|(w, _)| w),
      frame_height: self.size.map(|(_, h)| h),
      frames_per_second: Some(self.frames_per_second(now)),
      ..Default::default()
    }
  }
}

/// The frames of an inbound video stream as its packets arrive: a frame is
/// complete (webrtc-stats `framesReceived`) when its packets, from the one
/// after the previous frame's last (RTP marker) packet through its own
/// marker packet, all arrived in sequence. There is no jitter buffer, so a
/// frame with a packet missing or out of order is not counted, as the frame
/// assemblers (`encoded_frames.rs`) drop it; the first frame, whose start
/// can't be told, is not counted either.
#[derive(Debug, Default)]
pub struct ReceivedVideo {
  pub frames_received: u32,
  /// The RTP timestamp of the frame in the making.
  timestamp: Option<u32>,
  /// The sequence number the next packet should have.
  next: Option<u16>,
  /// Whether the frame in the making lost a packet (or its start).
  broken: bool,
  /// Whether the last packet ended a frame.
  ended: bool,
}

impl ReceivedVideo {
  /// A received packet without a payload: padding, or a ULPFEC packet of a
  /// RED stream (the engine delivers it emptied). It carries no frame but
  /// takes a sequence number of the stream, so the next packet is still in
  /// sequence after it; one that comes after a gap leaves the next frame
  /// uncounted, as its start may be what was lost.
  pub fn empty(&mut self, header: &rtci::rtp::Header) {
    if self.next != Some(header.sequence_number) {
      self.broken = true;
      self.ended = false;
    }
    self.next = Some(header.sequence_number.wrapping_add(1));
  }

  /// A received packet with a payload; returns whether it completed a frame.
  pub fn packet(&mut self, header: &rtci::rtp::Header) -> bool {
    let in_sequence = self.next == Some(header.sequence_number);
    if self.timestamp != Some(header.timestamp) {
      // A new frame starts whole only right after a frame's last packet.
      self.timestamp = Some(header.timestamp);
      self.broken = !(self.ended && in_sequence);
    } else if !in_sequence {
      self.broken = true;
    }
    self.next = Some(header.sequence_number.wrapping_add(1));
    self.ended = header.marker;
    if !header.marker {
      return false;
    }
    self.timestamp = None;
    if self.broken {
      return false;
    }
    self.frames_received = self.frames_received.saturating_add(1);
    true
  }
}

/// At most this many inbound video streams are followed per connection.
const MAX_RECEIVED_VIDEO_STREAMS: usize = 64;

/// A synchronization or contributing source a receiver heard from.
#[derive(Clone, Debug)]
pub struct Source {
  pub source: u32,
  pub contributing: bool,
  /// When its last packet arrived, in ms since the epoch.
  pub timestamp: f64,
  pub rtp_timestamp: u32,
}

/// Sources older than this are not reported (the spec's 10 seconds).
const SOURCE_LIFETIME_MS: f64 = 10_000.0;

fn epoch_ms() -> f64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_secs_f64() * 1000.0)
    .unwrap_or(0.0)
}

impl MediaState {
  /// Records the sources of a received RTP packet.
  pub fn saw_rtp(&mut self, key: u32, header: &rtci::rtp::Header) {
    let now = epoch_ms();
    let list = self.sources.entry(key).or_default();
    let mut upsert = |source: u32, contributing: bool| {
      match list
        .iter_mut()
        .find(|s| s.source == source && s.contributing == contributing)
      {
        Some(s) => {
          s.timestamp = now;
          s.rtp_timestamp = header.timestamp;
        }
        None => {
          // Bounded: a stream can't carry more than 15 CSRCs a packet,
          // and stale ones are dropped below.
          list.push(Source {
            source,
            contributing,
            timestamp: now,
            rtp_timestamp: header.timestamp,
          });
        }
      }
    };
    upsert(header.ssrc, false);
    for csrc in &header.csrc {
      upsert(*csrc, true);
    }
    list.retain(|s| now - s.timestamp <= SOURCE_LIFETIME_MS);
  }
}

impl Core {
  /// A received RTP packet of a video receiver, for its stream's
  /// `framesReceived` (padding-only packets carry no frame).
  pub(crate) fn count_received_frame(
    &mut self,
    key: u32,
    packet: &rtci::rtp::Packet,
  ) {
    if self.media.kinds.get(&key) != Some(&RtpCodecKind::Video) {
      return;
    }
    let ssrc = packet.header.ssrc;
    let streams = &mut self.media.received_video;
    if !streams.contains_key(&ssrc)
      && streams.len() >= MAX_RECEIVED_VIDEO_STREAMS
    {
      return;
    }
    let video = streams.entry(ssrc).or_default();
    if packet.payload.is_empty() {
      video.empty(&packet.header);
      return;
    }
    if video.packet(&packet.header) {
      let frames_received = video.frames_received;
      self.pc.update_decoder_stats(
        ssrc,
        rtci::statistics::DecoderStatsUpdate {
          frames_received: Some(frames_received),
          ..Default::default()
        },
      );
    }
  }

  /// Brings the members measured over a window (`framesPerSecond`) up to
  /// `now` before a report.
  pub(crate) fn refresh_media_stats(&mut self, now: Instant) {
    for (ssrc, video) in &mut self.media.sent_video {
      let frames_per_second = video.frames_per_second(now);
      self.pc.update_encoder_stats(
        *ssrc,
        rtci::statistics::EncoderStatsUpdate {
          frames_per_second: Some(frames_per_second),
          ..Default::default()
        },
      );
    }
  }
}

impl MediaState {
  fn new_key(&mut self) -> u32 {
    self.next_key += 1;
    self.next_key
  }
}

impl Core {
  /// Gives every engine transceiver a key (new ones are appended by the
  /// engine).
  pub(crate) fn sync_transceiver_keys(&mut self) {
    let count = self.pc.get_transceivers().count();
    while self.media.keys.len() < count {
      let key = self.media.new_key();
      let index = self.media.keys.len();
      self.media.keys.push(key);
      let kind = self
        .pc
        .rtp_receiver(index.into())
        .map(|r| r.track().kind())
        .filter(|k| *k != RtpCodecKind::Unspecified)
        .or_else(|| {
          self
            .pc
            .rtp_sender(index.into())
            .and_then(|s| s.track().map(|t| t.kind()))
        });
      if let Some(kind) = kind.filter(|k| *k != RtpCodecKind::Unspecified) {
        self.media.kinds.insert(key, kind);
      }
    }
  }

  /// After a description (or a rollback): drops the keys of the transceivers
  /// the engine removed from its set, which moves the later ones down (a
  /// rollback undoing the remote offer that created them, RFC 9429 section
  /// 5.7; an answer leaving a stopped transceiver's m= section rejected, W3C
  /// webrtc-pc 4.4.1.6), then keys the ones it added. The engine reports
  /// each removal by the index the transceiver had then, in removal order,
  /// so removing them in that order keeps the keys in step. An index past
  /// the keys is a transceiver the same call added and removed again.
  pub(crate) fn sync_removed_transceivers(&mut self) {
    for index in self.pc.take_removed_transceivers() {
      if index >= self.media.keys.len() {
        continue;
      }
      let key = self.media.keys.remove(index);
      self.forget_transceiver(key);
    }
    self.sync_transceiver_keys();
  }

  /// Per-key state of a transceiver that left the set.
  fn forget_transceiver(&mut self, key: u32) {
    let media = &mut self.media;
    media.kinds.remove(&key);
    media.track_keys.retain(|_, k| *k != key);
    media.reading.remove(&key);
    media.paused.remove(&key);
    media.packetizers.remove(&key);
    media.track_codecs.remove(&key);
    media.flowing.remove(&key);
    media.dtmf.remove(&key);
    media.sources.remove(&key);
    media.fake.remove(&key);
  }

  pub(crate) fn index_of(&self, key: u32) -> Result<usize, Error> {
    self
      .media
      .keys
      .iter()
      .position(|k| *k == key)
      .ok_or_else(|| {
        Error::new(
          ErrorKind::InvalidState,
          "The transceiver is gone".to_string(),
        )
      })
  }

  pub(crate) fn add_transceiver(
    &mut self,
    arg: TransceiverArg,
  ) -> Result<u32, Error> {
    let kind = parse_kind(&arg.kind)?;
    let direction = parse_direction(&arg.direction)?;
    // Every W3C transceiver has a sender and a receiver: the engine's are
    // made by creating it sendrecv (a sender needs an encoding there), then
    // the asked-for direction is set.
    let mut encodings: Vec<RTCRtpEncodingParameters> = arg
      .send_encodings
      .iter()
      .map(|e| RTCRtpEncodingParameters {
        rtp_coding_parameters: RTCRtpCodingParameters {
          rid: e.rid.clone().unwrap_or_default(),
          ..Default::default()
        },
        active: e.active,
        codec: arg
          .codec
          .as_ref()
          .map(CodecArg::to_codec)
          .unwrap_or_default(),
        ..Default::default()
      })
      .collect();
    if encodings.is_empty() {
      encodings.push(RTCRtpEncodingParameters {
        active: true,
        codec: arg
          .codec
          .as_ref()
          .map(CodecArg::to_codec)
          .unwrap_or_default(),
        ..Default::default()
      });
    }
    let init = RTCRtpTransceiverInit::sendrecv()
      .with_streams(arg.streams.clone())
      .with_send_encodings(encodings.clone());
    let index = match &arg.track {
      Some(track) => {
        let stream = msid_streams(arg.streams.clone()).remove(0);
        let engine_track = MediaStreamTrack::new(
          stream,
          track.id.clone(),
          track.label.clone(),
          kind,
          encodings,
        );
        self
          .pc
          .add_transceiver_from_track(engine_track, Some(init))
          .map_err(crate::peer::rtc_err)?
      }
      None => self
        .pc
        .add_transceiver_from_kind(kind, Some(init))
        .map_err(crate::peer::rtc_err)?,
    };
    self.sync_transceiver_keys();
    let key = self.media.keys[index];
    self.media.kinds.insert(key, kind);
    if let Some(mut sender) = self.pc.rtp_sender(index.into()) {
      sender
        .set_streams(msid_streams(arg.streams))
        .map_err(crate::peer::rtc_err)?;
      // A transceiver made from a kind has no engine track (W3C null).
      if let Some(track) = sender.track() {
        let id = track.track_id().to_string();
        self.media.track_keys.insert(id, key);
      }
    }
    // RFC 9429 section 5.10: a remote offer's new media section takes a
    // transceiver `addTrack` created, never one `addTransceiver` did.
    if !arg.add_track
      && let Some(mut t) = self.pc.rtp_transceiver(index)
    {
      t.set_associable_with_remote_offer(false);
    }
    if arg.track.is_none() {
      self.media.paused.insert(key);
    }
    if let Some(codec) = &arg.codec {
      self.media.track_codecs.insert(key, codec.clone());
      let _ =
        self.set_codec_preferences_inner(index, &track_preferences(codec));
    }
    if direction != RTCRtpTransceiverDirection::Sendrecv
      && let Some(mut t) = self.pc.rtp_transceiver(index)
    {
      t.set_direction(direction).map_err(crate::peer::rtc_err)?;
    }
    Ok(key)
  }

  /// `addTrack` onto a transceiver JavaScript chose for reuse: the sender
  /// takes the track (its id and streams go in the msid) and starts sending.
  /// A transceiver a remote offer created has no engine sender until now; the
  /// engine hands out a sender only while the direction sends, so the
  /// direction gains `send` first. One `addTransceiver` created stays out of a
  /// remote offer's new m-sections (WPT checkAddTransceiverThenAddTrackPairs:
  /// browsers keep it unassociable), and `addTrack` keeps a transceiver a
  /// rolled-back remote offer created (W3C 4.4.1.6).
  pub(crate) fn attach_track(
    &mut self,
    key: u32,
    track: TrackArg,
    streams: Vec<String>,
  ) -> Result<(), Error> {
    let index = self.index_of(key)?;
    let kind = self.media.kinds.get(&key).copied().unwrap_or_default();
    let streams = msid_streams(streams);
    let stream = streams[0].clone();
    if let Some(mut t) = self.pc.rtp_transceiver(index) {
      let has_recv = t.direction().has_recv();
      t.set_direction(RTCRtpTransceiverDirection::from_send_recv(
        true, has_recv,
      ))
      .map_err(crate::peer::rtc_err)?;
      t.keep_on_rollback();
    }
    let has_sender = self
      .pc
      .rtp_transceiver(index)
      .is_some_and(|t| t.sender().is_some());
    if !has_sender {
      self
        .pc
        .add_track_to_transceiver(
          index,
          MediaStreamTrack::new(
            stream,
            track.id.clone(),
            track.label,
            kind,
            vec![RTCRtpEncodingParameters {
              active: true,
              ..Default::default()
            }],
          ),
        )
        .map_err(crate::peer::rtc_err)?;
      if let Some(mut sender) = self.pc.rtp_sender(index.into()) {
        sender.set_streams(streams).map_err(crate::peer::rtc_err)?;
      }
      self.media.track_keys.insert(track.id, key);
      self.media.paused.remove(&key);
      return Ok(());
    }
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Err(Error::new(
        ErrorKind::InvalidState,
        "The transceiver has no sender".to_string(),
      ));
    };
    // A sender made from a kind has no engine track: the new one takes one
    // active encoding, unless the sender has encodings of its own (which
    // the engine keeps, with their SSRCs).
    let codings = sender.track().map_or_else(
      || {
        vec![RTCRtpEncodingParameters {
          active: true,
          ..Default::default()
        }]
      },
      |t| t.codings().to_vec(),
    );
    let old = sender.track().map(|t| t.track_id().to_string());
    sender
      .replace_track(Some(MediaStreamTrack::new(
        stream,
        track.id.clone(),
        track.label,
        kind,
        codings,
      )))
      .map_err(crate::peer::rtc_err)?;
    sender.set_streams(streams).map_err(crate::peer::rtc_err)?;
    if let Some(old) = old {
      self.media.track_keys.remove(&old);
    }
    self.media.track_keys.insert(track.id, key);
    self.media.paused.remove(&key);
    Ok(())
  }

  /// A transceiver a remote offer created has no engine sender. Made to send
  /// (a sending direction, or `replaceTrack` with a track) without `addTrack`,
  /// it gets one: SSRCs in the answer, an outbound stream. A rollback still
  /// removes it (only `addTrack` keeps it).
  fn ensure_sender(&mut self, key: u32) {
    if let Ok(index) = self.index_of(key) {
      let _ = self.pc.ensure_transceiver_sender(index);
    }
  }

  pub(crate) fn set_sender_paused(&mut self, key: u32, paused: bool) {
    if paused {
      self.media.paused.insert(key);
    } else {
      self.ensure_sender(key);
      self.media.paused.remove(&key);
    }
  }

  /// The sender's track changed: `codec` is the new track's when it is an
  /// `EncodedMediaTrack` (what its frames are in), `None` for any other
  /// track or none.
  pub(crate) fn set_sender_track_codec(
    &mut self,
    key: u32,
    codec: Option<CodecArg>,
  ) {
    match codec {
      Some(codec) => {
        self.media.track_codecs.insert(key, codec);
      }
      None => {
        self.media.track_codecs.remove(&key);
      }
    }
  }

  pub(crate) fn set_streams(
    &mut self,
    key: u32,
    streams: Vec<String>,
  ) -> Result<(), Error> {
    let index = self.index_of(key)?;
    if let Some(mut sender) = self.pc.rtp_sender(index.into()) {
      sender
        .set_streams(msid_streams(streams))
        .map_err(crate::peer::rtc_err)?;
    }
    Ok(())
  }

  pub(crate) fn set_direction(
    &mut self,
    key: u32,
    direction: &str,
  ) -> Result<(), Error> {
    let direction = parse_direction(direction)?;
    let index = self.index_of(key)?;
    if direction.has_send() {
      self.ensure_sender(key);
    }
    if let Some(mut t) = self.pc.rtp_transceiver(index) {
      t.set_direction(direction).map_err(crate::peer::rtc_err)?;
    }
    Ok(())
  }

  pub(crate) fn stop_transceiver(&mut self, key: u32) -> Result<(), Error> {
    let index = self.index_of(key)?;
    self.media.paused.insert(key);
    self.media.reading.remove(&key);
    if let Some(mut t) = self.pc.rtp_transceiver(index) {
      t.stop().map_err(crate::peer::rtc_err)?;
    }
    Ok(())
  }

  fn set_codec_preferences_inner(
    &mut self,
    index: usize,
    codecs: &[CodecArg],
  ) -> Result<(), Error> {
    let kind = self
      .media
      .kinds
      .get(&self.media.keys[index])
      .copied()
      .unwrap_or_default();
    let params: Vec<RTCRtpCodecParameters> = codecs
      .iter()
      .map(|c| RTCRtpCodecParameters {
        rtp_codec: c.to_codec(),
        payload_type: 0,
      })
      .collect();
    if let Some(mut t) = self.pc.rtp_transceiver(index) {
      t.set_codec_preferences(params).map_err(|e| {
        Error::new(
          ErrorKind::InvalidModification,
          format!("setCodecPreferences: {e} ({} codec)", kind_str(kind)),
        )
      })?;
    }
    Ok(())
  }

  pub(crate) fn set_codec_preferences(
    &mut self,
    key: u32,
    codecs: Vec<CodecArg>,
  ) -> Result<(), Error> {
    let index = self.index_of(key)?;
    self.set_codec_preferences_inner(index, &codecs)
  }

  /// `setHeaderExtensionsToNegotiate()` and its effect on the next offer or
  /// answer (webrtc-extensions): the URIs this transceiver's media section
  /// may carry. JavaScript hands the list over before each offer and answer.
  pub(crate) fn set_header_extensions_to_negotiate(
    &mut self,
    key: u32,
    uris: Vec<String>,
  ) -> Result<(), Error> {
    let index = self.index_of(key)?;
    let Some(mut t) = self.pc.rtp_transceiver(index) else {
      return Ok(());
    };
    // The engine takes the whole list with a direction per extension: the
    // ones JavaScript names are negotiated (an extension stopped before
    // comes back "sendrecv"), the others "stopped".
    let list: Vec<RTCRtpHeaderExtensionToNegotiate> = t
      .get_header_extensions_to_negotiate()
      .into_iter()
      .map(|mut e| {
        if !uris.contains(&e.uri) {
          e.direction = RTCRtpTransceiverDirection::Stopped;
        } else if e.direction == RTCRtpTransceiverDirection::Stopped {
          e.direction = RTCRtpTransceiverDirection::Sendrecv;
        }
        e
      })
      .collect();
    // JavaScript refuses to stop an extension every WebRTC endpoint must
    // implement (webrtc-extensions; RFC 8834 section 5.2), as the engine
    // does: what reaches here is what the engine takes.
    t.set_header_extensions_to_negotiate(list)
      .map_err(|e| Error::new(ErrorKind::InvalidModification, e.to_string()))?;
    Ok(())
  }

  /// `RTCConfiguration.rtpHeaderEncryptionPolicy` and
  /// `alwaysNegotiateDataChannels` (webrtc-extensions).
  pub(crate) fn set_negotiation_options(
    &mut self,
    rtp_header_encryption_policy: &str,
    always_negotiate_data_channels: bool,
  ) -> Result<(), Error> {
    let policy = match rtp_header_encryption_policy {
      "disable" => RTCRtpHeaderEncryptionPolicy::Disable,
      "negotiate" => RTCRtpHeaderEncryptionPolicy::Negotiate,
      "require" => RTCRtpHeaderEncryptionPolicy::Require,
      other => {
        return Err(Error::new(
          ErrorKind::Type,
          format!("'{other}' is not a valid RTCRtpHeaderEncryptionPolicy"),
        ));
      }
    };
    self
      .pc
      .set_rtp_header_encryption_policy(policy)
      .map_err(crate::peer::rtc_err)?;
    self
      .pc
      .set_always_negotiate_data_channels(always_negotiate_data_channels)
      .map_err(crate::peer::rtc_err)?;
    Ok(())
  }

  pub(crate) fn transceivers(&mut self) -> Vec<TransceiverInfo> {
    self.sync_transceiver_keys();
    let remote = self
      .pc
      .remote_description()
      .map(|d| sections(&d.sdp))
      .unwrap_or_default();
    let mut out = Vec::with_capacity(self.media.keys.len());
    for (index, key) in self.media.keys.clone().into_iter().enumerate() {
      let Some(t) = self.pc.rtp_transceiver(index) else {
        continue;
      };
      let mid = t.mid().clone();
      let direction = direction_str(t.direction());
      let current_direction = t.current_direction().and_then(direction_str);
      let section = mid.as_ref().and_then(|m| remote.get(m)).cloned();
      // The remote side doesn't send on this section (now): its track is
      // muted, and the next RTP that arrives unmutes it again.
      if section.as_ref().is_some_and(|s| {
        s.rejected || !matches!(s.direction.as_str(), "sendrecv" | "sendonly")
      }) {
        self.media.flowing.remove(&key);
      }
      let kind = match self.media.kinds.get(&key) {
        Some(kind) => kind_str(*kind).to_string(),
        None => {
          let kind = section
            .as_ref()
            .and_then(|s| parse_kind(&s.kind).ok())
            .unwrap_or_default();
          if kind != RtpCodecKind::Unspecified {
            self.media.kinds.insert(key, kind);
          }
          kind_str(kind).to_string()
        }
      };
      // A receiver's engine track id reaches the RTP it delivers.
      if let Some(r) = self.pc.rtp_receiver(index.into()) {
        let id = r.track().track_id().to_string();
        if !id.is_empty() {
          self.media.track_keys.insert(id, key);
        }
      }
      out.push(TransceiverInfo {
        key,
        kind,
        mid,
        direction,
        current_direction,
        remote: section,
      });
    }
    out
  }

  /// The codecs of the transceiver's m-section in the current local
  /// (`local`) or remote description, in the section's order.
  fn negotiated_section_codecs(
    &mut self,
    index: usize,
    local: bool,
  ) -> Option<(String, Vec<(u8, CodecArg)>)> {
    let mid = self.pc.rtp_transceiver(index)?.mid().clone()?;
    let sdp = if local {
      self
        .pc
        .current_local_description()
        .or(self.pc.pending_local_description())
        .map(|d| d.sdp)
    } else {
      self
        .pc
        .current_remote_description()
        .or(self.pc.remote_description())
        .map(|d| d.sdp.clone())
    }?;
    section_codecs(&sdp, &mid)
  }

  pub(crate) fn sender_parameters(
    &mut self,
    key: u32,
  ) -> Result<serde_json::Value, Error> {
    let index = self.index_of(key)?;
    // webrtc-pc 5.2 getParameters(): the codecs negotiated for sending. The
    // set is the engine's own (its sender's codecs: the formats of the
    // remote description this side can send, since rtci 0.3 also those a
    // remote answer added beyond the offer, RFC 9429 5.11, DENEXT.md item
    // 572); each is written as the remote description has it (its payload
    // type and fmtp line, RFC 9429 5.3.1), in the remote m= line's order of
    // preference.
    let remote_section = self.negotiated_section_codecs(index, false);
    let remote_codecs = remote_section
      .clone()
      .map(|(kind, codecs)| sendable_codecs(&kind, codecs));
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      // A transceiver a remote offer made has no engine sender until it
      // sends; what it may send is negotiated all the same.
      return Ok(match remote_codecs {
        Some(codecs) => serde_json::json!({
          "codecs": codecs
            .iter()
            .map(|(pt, c)| section_codec_json(*pt, c))
            .collect::<Vec<_>>(),
          "headerExtensions": [],
          "encodings": [],
        }),
        None => serde_json::Value::Null,
      });
    };
    let params = sender.get_parameters().clone();
    let codecs = match remote_codecs {
      // The engine holds no send codecs for a transceiver negotiated not
      // to send; getParameters() lists what the remote side would take all
      // the same (WPT RTCRtpParameters-codecs "should have codecs after
      // negotiation", a recvonly answerer).
      Some(codecs) if params.rtp_parameters.codecs.is_empty() => codecs
        .iter()
        .map(|(pt, c)| section_codec_json(*pt, c))
        .collect(),
      Some(_) => negotiated_send_codecs(
        &params.rtp_parameters.codecs,
        remote_section
          .as_ref()
          .map_or(&[][..], |(_, c)| c.as_slice()),
      ),
      None => params
        .rtp_parameters
        .codecs
        .iter()
        .map(codec_params_json)
        .collect(),
    };
    Ok(serde_json::json!({
      "codecs": codecs,
      "headerExtensions": params.rtp_parameters.header_extensions.iter().map(|h| serde_json::json!({
        "uri": h.uri, "id": h.id, "encrypted": h.encrypted,
      })).collect::<Vec<_>>(),
      "encodings": params.encodings.iter().map(|e| serde_json::json!({
        "rid": e.rtp_coding_parameters.rid,
        "ssrc": e.rtp_coding_parameters.ssrc,
      })).collect::<Vec<_>>(),
    }))
  }

  pub(crate) fn receiver_parameters(
    &mut self,
    key: u32,
  ) -> Result<serde_json::Value, Error> {
    let index = self.index_of(key)?;
    // webrtc-pc 5.3 getParameters(): the codecs the receiver is prepared to
    // receive, which are the local description's for its m-section.
    let local_codecs = self.negotiated_section_codecs(index, true);
    let Some(mut receiver) = self.pc.rtp_receiver(index.into()) else {
      return Ok(serde_json::Value::Null);
    };
    let params = receiver.get_parameters().clone();
    let codecs: Vec<serde_json::Value> = match local_codecs {
      Some((_, codecs)) => codecs
        .iter()
        .map(|(pt, c)| section_codec_json(*pt, c))
        .collect(),
      None => params
        .rtp_parameters
        .codecs
        .iter()
        .map(codec_params_json)
        .collect(),
    };
    Ok(serde_json::json!({
      "codecs": codecs,
      "headerExtensions": params.rtp_parameters.header_extensions.iter().map(|h| serde_json::json!({
        "uri": h.uri, "id": h.id, "encrypted": h.encrypted,
      })).collect::<Vec<_>>(),
    }))
  }

  /// `getSynchronizationSources()` / `getContributingSources()`: the
  /// sources heard in the last 10 seconds, most recent first, with
  /// timestamps on the wall clock as the spec has them (ms since the epoch).
  pub(crate) fn receiver_sources(
    &mut self,
    key: u32,
    contributing: bool,
  ) -> Result<Vec<serde_json::Value>, Error> {
    self.index_of(key)?;
    let now = epoch_ms();
    let mut list: Vec<Source> = self
      .media
      .sources
      .get(&key)
      .map(|l| {
        l.iter()
          .filter(|s| {
            s.contributing == contributing
              && now - s.timestamp <= SOURCE_LIFETIME_MS
          })
          .cloned()
          .collect()
      })
      .unwrap_or_default();
    list.sort_by(|a, b| b.timestamp.total_cmp(&a.timestamp));
    Ok(
      list
        .into_iter()
        .map(|s| {
          serde_json::json!({
            "timestamp": s.timestamp,
            "source": s.source,
            "rtpTimestamp": s.rtp_timestamp,
          })
        })
        .collect(),
    )
  }

  /// `Deno.webrtc` `writeRtp`: a finished RTP packet; the SSRC becomes the
  /// sender's (its first encoding's) and an unknown payload type the
  /// negotiated one.
  pub(crate) fn write_rtp(
    &mut self,
    key: u32,
    data: &[u8],
  ) -> Result<bool, Error> {
    if self.media.paused.contains(&key) {
      return Ok(false);
    }
    let index = self.index_of(key)?;
    let mut buf = data;
    let mut packet =
      rtci::rtp::packet::Packet::unmarshal(&mut buf).map_err(|e| {
        Error::new(ErrorKind::Type, format!("Not an RTP packet: {e}"))
      })?;
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(false);
    };
    let Some(ssrc) = sender.ssrcs().next() else {
      return Ok(false);
    };
    packet.header.ssrc = ssrc;
    // The packet's payload is in the track's codec: one with a payload type
    // that isn't negotiated goes out on that codec's, and none goes out
    // while it isn't negotiated (the engine would rewrite the payload type
    // to another format's, [`sending_codec`]).
    let params = sender.get_parameters();
    let negotiated = params
      .rtp_parameters
      .codecs
      .iter()
      .any(|c| c.payload_type == packet.header.payload_type);
    if !negotiated {
      match sending_codec(params, self.media.track_codecs.get(&key)) {
        Some(codec) => packet.header.payload_type = codec.payload_type,
        None => return Ok(false),
      }
    }
    match sender.write_rtp(Instant::now(), packet) {
      Ok(()) => Ok(true),
      // Not negotiated (yet): dropped, as a sender that isn't sending
      // drops what its track produces.
      Err(_) => Ok(false),
    }
  }

  /// `Deno.webrtc` `writeFrame`: one encoded frame, cut into RTP packets
  /// for the negotiated codec; `samples` advances the RTP timestamp.
  pub(crate) fn write_frame(
    &mut self,
    key: u32,
    data: &[u8],
    duration_ms: f64,
  ) -> Result<bool, Error> {
    self.write_frame_at(key, data, duration_ms, None)
  }

  /// The packetizer of the format the sender sends ([`sending_codec`]),
  /// read from the engine sender for every frame, so each applied
  /// description that changes it (an answer that leads with another codec, a
  /// renegotiation) switches it, and made anew when the format, its payload
  /// type or the SSRC changed; `None` before negotiation, while the sender
  /// is paused, or for an `EncodedMediaTrack` whose codec was not
  /// negotiated.
  fn sender_packetizer(
    &mut self,
    key: u32,
  ) -> Result<Option<&mut SenderPacketizer>, Error> {
    if self.media.paused.contains(&key) {
      return Ok(None);
    }
    let index = self.index_of(key)?;
    let now = Instant::now();
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(None);
    };
    let Some(ssrc) = sender.ssrcs().next() else {
      return Ok(None);
    };
    let Some(codec) =
      sending_codec(sender.get_parameters(), self.media.track_codecs.get(&key))
    else {
      // Nothing that was cut for an earlier format is kept.
      self.media.packetizers.remove(&key);
      return Ok(None);
    };
    // What the engine adds to each packet changes with a negotiation (the
    // extensions, the mid, the rids, RTX), and the size with a path report.
    let mtu = rtp_mtu(
      self.media.path_datagram_limit,
      sender.max_packet_expansion(),
    );
    // `Some(kept)`: a new packetizer is needed; `kept` is the sequence and
    // timestamp to go on with when only the size changed.
    let renew = match self.media.packetizers.get(&key) {
      Some(p)
        if p.ssrc == ssrc
          && p.payload_type == codec.payload_type
          && p.mime_type.eq_ignore_ascii_case(&codec.rtp_codec.mime_type) =>
      {
        (p.mtu != mtu).then(|| Some((p.sequencer.clone_to(), p.timestamp)))
      }
      _ => Some(None),
    };
    if let Some(kept) = renew {
      let Some(payloader) = payloader_for(&codec.rtp_codec.mime_type) else {
        return Err(Error::new(
          ErrorKind::NotSupported,
          format!(
            "writeFrame can't packetize {}; write RTP packets instead",
            codec.rtp_codec.mime_type
          ),
        ));
      };
      let (sequencer, timestamp) = kept.unwrap_or_else(|| {
        let mut start = [0u8; 4];
        crate::crypto_compat::fill_random(&mut start);
        (
          Box::new(rtci::rtp::sequence::new_random_sequencer()),
          u32::from_le_bytes(start),
        )
      });
      let packetizer = rtci::rtp::packetizer::new_packetizer(
        now,
        mtu,
        codec.payload_type,
        ssrc,
        payloader,
        sequencer.clone_to(),
        codec.rtp_codec.clock_rate,
      );
      self.media.packetizers.insert(
        key,
        SenderPacketizer {
          ssrc,
          payload_type: codec.payload_type,
          mime_type: codec.rtp_codec.mime_type.clone(),
          clock_rate: codec.rtp_codec.clock_rate,
          timestamp,
          mtu,
          sequencer,
          packetizer: Box::new(packetizer),
        },
      );
    }
    Ok(self.media.packetizers.get_mut(&key))
  }

  /// Takes the RTP timestamp of a sender's next frame of `duration_ms`
  /// (an encoded transform's frame, written later with
  /// [`write_frame_at`](Self::write_frame_at)), with what its metadata
  /// names: `None` before negotiation.
  pub(crate) fn reserve_frame(
    &mut self,
    key: u32,
    duration_ms: f64,
  ) -> Result<Option<SenderFrameInfo>, Error> {
    let Some(p) = self.sender_packetizer(key)? else {
      return Ok(None);
    };
    let samples = ((duration_ms / 1000.0) * p.clock_rate as f64).round() as u32;
    let rtp_timestamp = p.timestamp;
    p.timestamp = p.timestamp.wrapping_add(samples);
    Ok(Some(SenderFrameInfo {
      synchronization_source: p.ssrc,
      payload_type: p.payload_type,
      mime_type: p.mime_type.clone(),
      rtp_timestamp,
    }))
  }

  /// Writes one encoded frame on a sender, cut into RTP packets: at the next
  /// timestamp, or at `rtp_timestamp` (one [`reserve_frame`](Self::reserve_frame)
  /// took). Returns whether it went out.
  pub(crate) fn write_frame_at(
    &mut self,
    key: u32,
    data: &[u8],
    duration_ms: f64,
    rtp_timestamp: Option<u32>,
  ) -> Result<bool, Error> {
    let index = self.index_of(key)?;
    let now = Instant::now();
    let Some(p) = self.sender_packetizer(key)? else {
      return Ok(false);
    };
    let samples = ((duration_ms / 1000.0) * p.clock_rate as f64).round() as u32;
    let timestamp = match rtp_timestamp {
      Some(t) => t,
      None => {
        let t = p.timestamp;
        p.timestamp = p.timestamp.wrapping_add(samples);
        t
      }
    };
    let mime_type = p.mime_type.clone();
    let ssrc = p.ssrc;
    let mut packets = p
      .packetizer
      .packetize(now, &Bytes::copy_from_slice(data), samples)
      .map_err(|e| {
        Error::new(ErrorKind::Type, format!("Could not packetize: {e}"))
      })?;
    // The timestamps are ours, so a frame's metadata can name its own.
    for packet in &mut packets {
      packet.header.timestamp = timestamp;
    }
    let is_fake = self.media.fake.contains_key(&key);
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(false);
    };
    // wpt100:hdrext — the negotiated audio level (RFC 6464) on each packet
    // and the absolute capture time on the frame's first one.
    let (level_id, capture_id) = {
      let exts = &sender.get_parameters().rtp_parameters.header_extensions;
      let mut level_id = None;
      let mut capture_id = None;
      let audio = is_audio_mime(&mime_type);
      for h in exts {
        if audio
          && level_id.is_none()
          && h.uri == rtci::sdp::extmap::AUDIO_LEVEL_URI
        {
          level_id = u8::try_from(h.id).ok();
        } else if capture_id.is_none()
          && h.uri == crate::header_extensions::ABS_CAPTURE_TIME_URI
        {
          capture_id = u8::try_from(h.id).ok();
        }
      }
      (level_id, capture_id)
    };
    if let Some(id) = level_id
      && let Some(level) =
        crate::header_extensions::audio_level_for(&mime_type, data, is_fake)
    {
      let payload = crate::header_extensions::audio_level_payload(level);
      for packet in &mut packets {
        let _ = packet.header.set_extension(id, payload.clone());
      }
    }
    if let Some(id) = capture_id
      && let Some(first) = packets.first_mut()
      && let Some(payload) = crate::header_extensions::abs_capture_time_payload(
        std::time::SystemTime::now(),
      )
    {
      let _ = first.header.set_extension(id, payload);
    }
    let mut sent = false;
    for packet in packets {
      sent |= sender.write_rtp(now, packet).is_ok();
    }
    // A video frame that reached the sender counts in its stream's encoder
    // stats, and in `framesSent` when it went out.
    if is_video_mime(&mime_type) {
      let video = self.media.sent_video.entry(ssrc).or_default();
      video.frame(&mime_type, data, sent, now);
      let update = video.update(now);
      self.pc.update_encoder_stats(ssrc, update);
    }
    Ok(sent)
  }

  /// A fake capture device's next frame for a sender (one with an encoded
  /// transform, which writes it later), in the codec it negotiated: its
  /// bytes, duration and whether it is a key frame, and the frame's
  /// metadata. `None` before negotiation or for a codec there is no clip of.
  pub(crate) fn fake_frame(
    &mut self,
    key: u32,
    stereo: bool,
  ) -> Result<Option<FakeFrame>, Error> {
    let Some(mime) = self.sender_packetizer(key)?.map(|p| p.mime_type.clone())
    else {
      return Ok(None);
    };
    let cursor = self.media.fake.entry(key).or_default();
    let Some((data, duration_ms)) = cursor.advance(&mime, stereo) else {
      return Ok(None);
    };
    let Some(info) = self.reserve_frame(key, duration_ms)? else {
      return Ok(None);
    };
    Ok(Some(FakeFrame {
      data: crate::peer::Payload::new(data.to_vec()),
      duration_ms,
      key_frame: is_key_frame(&mime, data),
      width_height: frame_size(&mime, data),
      info,
      audio_level: crate::header_extensions::audio_level(&mime, data),
    }))
  }

  /// A fake capture device's next frame (`fake_media.rs`) on a sender, in
  /// the codec it negotiated; `stereo` takes Opus' two-channel clip.
  /// Returns whether it went out (false before negotiation, or for a codec
  /// there is no clip of).
  pub(crate) fn write_fake(
    &mut self,
    key: u32,
    stereo: bool,
  ) -> Result<bool, Error> {
    if self.media.paused.contains(&key) {
      return Ok(false);
    }
    let index = self.index_of(key)?;
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(false);
    };
    // The device encodes in the format the sender sends.
    let Some(mime) =
      sending_codec(sender.get_parameters(), self.media.track_codecs.get(&key))
        .map(|c| c.rtp_codec.mime_type)
    else {
      return Ok(false);
    };
    let cursor = self.media.fake.entry(key).or_default();
    let Some((frame, duration)) = cursor.advance(&mime, stereo) else {
      return Ok(false);
    };
    self.write_frame(key, frame, duration)
  }

  /// `RTCDTMFSender`: one RFC 4733 event (0-9 → 0-9, `*` 10, `#` 11, A-D
  /// 12-15) lasting `duration_ms`: a start packet (marker set) and the end
  /// packet three times, on the negotiated telephone-event payload type at
  /// the clock of the sender's audio codec. Returns whether it went out.
  pub(crate) fn send_dtmf(
    &mut self,
    key: u32,
    event: u8,
    duration_ms: u32,
  ) -> Result<bool, Error> {
    let index = self.index_of(key)?;
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(false);
    };
    let Some(ssrc) = sender.ssrcs().next() else {
      return Ok(false);
    };
    let params = sender.get_parameters().clone();
    let codecs = &params.rtp_parameters.codecs;
    let primary_rate = codecs
      .iter()
      .find(|c| {
        let m = c.rtp_codec.mime_type.to_ascii_lowercase();
        !m.ends_with("/telephone-event")
          && !m.ends_with("/cn")
          && !m.ends_with("/red")
          && !m.ends_with("/rtx")
      })
      .map(|c| c.rtp_codec.clock_rate);
    let events: Vec<&RTCRtpCodecParameters> = codecs
      .iter()
      .filter(|c| {
        c.rtp_codec
          .mime_type
          .eq_ignore_ascii_case("audio/telephone-event")
      })
      .collect();
    let Some(codec) = events
      .iter()
      .find(|c| Some(c.rtp_codec.clock_rate) == primary_rate)
      .or_else(|| events.first())
    else {
      return Ok(false);
    };
    let (payload_type, clock_rate) =
      (codec.payload_type, codec.rtp_codec.clock_rate);
    let entry = self.media.dtmf.entry(key).or_insert_with(|| {
      let mut seed = [0u8; 6];
      crate::crypto_compat::fill_random(&mut seed);
      (
        u16::from_le_bytes([seed[0], seed[1]]),
        u32::from_le_bytes([seed[2], seed[3], seed[4], seed[5]]),
      )
    });
    let (mut seq, timestamp) = *entry;
    let samples = (u64::from(duration_ms) * u64::from(clock_rate) / 1000)
      .min(u64::from(u16::MAX)) as u16;
    let now = Instant::now();
    let packet = |seq: u16, end: bool, marker: bool, duration: u16| {
      let flags = if end { 0x80 } else { 0x00 } | 10; // volume -10 dBm0
      let d = duration.to_be_bytes();
      rtci::rtp::packet::Packet {
        header: rtci::rtp::Header {
          version: 2,
          marker,
          payload_type,
          sequence_number: seq,
          timestamp,
          ssrc,
          ..Default::default()
        },
        payload: Bytes::copy_from_slice(&[event, flags, d[0], d[1]]),
      }
    };
    let mut sent = false;
    let Some(mut sender) = self.pc.rtp_sender(index.into()) else {
      return Ok(false);
    };
    sent |= sender.write_rtp(now, packet(seq, false, true, 0)).is_ok();
    for _ in 0..3 {
      seq = seq.wrapping_add(1);
      sent |= sender
        .write_rtp(now, packet(seq, true, false, samples))
        .is_ok();
    }
    *self.media.dtmf.get_mut(&key).unwrap() = (
      seq.wrapping_add(1),
      timestamp.wrapping_add(u32::from(samples)),
    );
    Ok(sent)
  }

  /// `Deno.webrtc` `requestKeyFrame`: a PLI to the remote sender.
  pub(crate) fn request_key_frame(&mut self, key: u32) -> Result<bool, Error> {
    let index = self.index_of(key)?;
    let Some(mut receiver) = self.pc.rtp_receiver(index.into()) else {
      return Ok(false);
    };
    let ssrcs: Vec<u32> = receiver.track().ssrcs().collect();
    let mut sent = false;
    for media_ssrc in ssrcs {
      sent |= write_pli(&mut receiver, media_ssrc, Instant::now());
    }
    Ok(sent)
  }

  /// A receiver's frame assembler lost a frame of the stream `media_ssrc`
  /// and has seen no key frame since: a PLI to the remote sender (RFC 4585
  /// section 6.3.1), at most once per [`KEY_FRAME_REQUEST_INTERVAL`] per
  /// stream. Returns whether one was sent.
  pub(crate) fn request_key_frame_after_loss(
    &mut self,
    key: u32,
    media_ssrc: u32,
    now: Instant,
  ) -> bool {
    let requests = &mut self.media.loss_key_frame_requests;
    if requests.get(&media_ssrc).is_some_and(|last| {
      now.saturating_duration_since(*last) < KEY_FRAME_REQUEST_INTERVAL
    }) {
      return false;
    }
    // Bounded: only streams that asked within the interval are kept.
    requests.retain(|_, last| {
      now.saturating_duration_since(*last) < KEY_FRAME_REQUEST_INTERVAL
    });
    let Ok(index) = self.index_of(key) else {
      return false;
    };
    let Some(mut receiver) = self.pc.rtp_receiver(index.into()) else {
      return false;
    };
    let sent = write_pli(&mut receiver, media_ssrc, now);
    if sent {
      self.media.loss_key_frame_requests.insert(media_ssrc, now);
      self.wrote_rtcp = true;
    }
    sent
  }

  pub(crate) fn key_for_track(&mut self, track_id: &str) -> Option<u32> {
    if let Some(key) = self.media.track_keys.get(track_id) {
      return Some(*key);
    }
    for (index, key) in self.media.keys.clone().into_iter().enumerate() {
      if let Some(r) = self.pc.rtp_receiver(index.into())
        && r.track().track_id() == track_id
      {
        self.media.track_keys.insert(track_id.to_string(), key);
        return Some(key);
      }
    }
    None
  }

  pub(crate) fn key_for_receiver_index(&self, index: usize) -> Option<u32> {
    self.media.keys.get(index).copied()
  }
}

/// A PLI for the stream `media_ssrc`, written by its receiver. The sender
/// SSRC is 0, as the engine's own requests have it.
fn write_pli(
  receiver: &mut rtci::rtp_transceiver::rtp_receiver::RTCRtpReceiver<'_>,
  media_ssrc: u32,
  now: Instant,
) -> bool {
  receiver
    .write_rtcp(
      now,
      vec![Box::new(PictureLossIndication {
        sender_ssrc: 0,
        media_ssrc,
      })],
    )
    .is_ok()
}

/// Whether an RTCP compound asks for a key frame (PLI or FIR).
pub fn wants_key_frame(packets: &[Box<dyn rtci::rtcp::Packet>]) -> bool {
  packets.iter().any(|p| {
    p.as_any().downcast_ref::<PictureLossIndication>().is_some()
      || p.as_any().downcast_ref::<FullIntraRequest>().is_some()
  })
}

fn section_codec_json(payload_type: u8, c: &CodecArg) -> serde_json::Value {
  let mut v = serde_json::to_value(c).unwrap_or(serde_json::Value::Null);
  if let Some(obj) = v.as_object_mut() {
    obj.insert("payloadType".to_string(), payload_type.into());
  }
  v
}

/// RFC 3551's static audio payload types, which may come without an
/// `a=rtpmap` line.
fn static_audio_codec(payload_type: u8) -> Option<(&'static str, u32)> {
  match payload_type {
    0 => Some(("PCMU", 8000)),
    3 => Some(("GSM", 8000)),
    4 => Some(("G723", 8000)),
    8 => Some(("PCMA", 8000)),
    9 => Some(("G722", 8000)),
    13 => Some(("CN", 8000)),
    18 => Some(("G729", 8000)),
    _ => None,
  }
}

/// The media kind and codecs (payload type, `a=rtpmap`, `a=fmtp`) of the
/// m-section of `sdp` whose mid is `mid`, in the m= line's format order. A
/// dynamic payload type with no `a=rtpmap` is left out.
pub fn section_codecs(
  sdp: &str,
  mid: &str,
) -> Option<(String, Vec<(u8, CodecArg)>)> {
  struct Section {
    kind: String,
    formats: Vec<String>,
    rtpmap: HashMap<String, String>,
    fmtp: HashMap<String, String>,
    mid: Option<String>,
  }
  let mut sections: Vec<Section> = Vec::new();
  for line in sdp.lines() {
    let line = line.trim_end();
    if let Some(m) = line.strip_prefix("m=") {
      let mut fields = m.split_ascii_whitespace();
      let kind = fields.next().unwrap_or_default().to_string();
      let formats = fields.skip(2).map(str::to_string).collect();
      sections.push(Section {
        kind,
        formats,
        rtpmap: HashMap::new(),
        fmtp: HashMap::new(),
        mid: None,
      });
      continue;
    }
    let Some(section) = sections.last_mut() else {
      continue;
    };
    if let Some(value) = line.strip_prefix("a=mid:") {
      section.mid = Some(value.trim().to_string());
    } else if let Some(value) = line.strip_prefix("a=rtpmap:") {
      if let Some((pt, rest)) = value.split_once(' ') {
        section
          .rtpmap
          .entry(pt.to_string())
          .or_insert_with(|| rest.trim().to_string());
      }
    } else if let Some(value) = line.strip_prefix("a=fmtp:")
      && let Some((pt, params)) = value.split_once(' ')
    {
      section
        .fmtp
        .entry(pt.to_string())
        .or_insert_with(|| params.trim().to_string());
    }
  }
  let section = sections
    .into_iter()
    .find(|s| s.mid.as_deref() == Some(mid))?;
  let audio = section.kind == "audio";
  let mut out: Vec<(u8, CodecArg)> = Vec::new();
  for format in &section.formats {
    let Ok(pt) = format.parse::<u8>() else {
      continue;
    };
    if out.iter().any(|(p, _)| *p == pt) {
      continue;
    }
    let (name, clock_rate, channels) = match section.rtpmap.get(format) {
      Some(map) => {
        let mut parts = map.split('/');
        let name = parts.next().unwrap_or_default().to_string();
        let clock_rate = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        let channels = parts.next().and_then(|c| c.parse().ok());
        (name, clock_rate, channels)
      }
      None => match static_audio_codec(pt).filter(|_| audio) {
        Some((name, clock_rate)) => (name.to_string(), clock_rate, None),
        None => continue,
      },
    };
    out.push((
      pt,
      CodecArg {
        mime_type: format!("{}/{name}", section.kind),
        clock_rate,
        // An audio codec without a channel count is mono (RFC 4566).
        channels: if audio { channels.or(Some(1)) } else { None },
        sdp_fmtp_line: section.fmtp.get(format).cloned(),
      },
    ));
  }
  Some((section.kind, out))
}

/// The send codecs this stack implements for `kind` (computed once).
fn supported_codecs(kind: &str) -> &'static [CodecArg] {
  static AUDIO: std::sync::OnceLock<Vec<CodecArg>> = std::sync::OnceLock::new();
  static VIDEO: std::sync::OnceLock<Vec<CodecArg>> = std::sync::OnceLock::new();
  let cell = match kind {
    "audio" => &AUDIO,
    "video" => &VIDEO,
    _ => return &[],
  };
  cell.get_or_init(|| {
    capabilities(kind, true)
      .ok()
      .flatten()
      .map(|c| c.codecs)
      .unwrap_or_default()
  })
}

fn is_rtx(c: &CodecArg) -> bool {
  c.mime_type.to_ascii_lowercase().ends_with("/rtx")
}

/// The `apt` (RFC 4588) of a retransmission format's fmtp line.
fn rtx_apt(c: &CodecArg) -> Option<u8> {
  c.sdp_fmtp_line.as_deref()?.split(';').find_map(|p| {
    p.trim()
      .strip_prefix("apt=")
      .and_then(|v| v.trim().parse().ok())
  })
}

/// Of a remote m-section's codecs, those this stack can send (same name,
/// clock rate and, for audio, channels as one it implements); a
/// retransmission format only with the primary it repairs.
fn sendable_codecs(
  kind: &str,
  codecs: Vec<(u8, CodecArg)>,
) -> Vec<(u8, CodecArg)> {
  let supported = supported_codecs(kind);
  let known = |c: &CodecArg| {
    supported.iter().any(|s| {
      s.mime_type.eq_ignore_ascii_case(&c.mime_type)
        && s.clock_rate == c.clock_rate
        && (kind != "audio" || s.channels == c.channels)
    })
  };
  let primaries: Vec<u8> = codecs
    .iter()
    .filter(|(_, c)| !is_rtx(c) && known(c))
    .map(|(pt, _)| *pt)
    .collect();
  codecs
    .into_iter()
    .filter(|(pt, c)| {
      if is_rtx(c) {
        known(c) && rtx_apt(c).is_some_and(|apt| primaries.contains(&apt))
      } else {
        primaries.contains(pt)
      }
    })
    .collect()
}

/// The engine sender's codecs (`engine`, in the remote description's
/// payload types) as `getParameters()` lists them: each written as the
/// remote m-section (`section`) has it, in that section's order, and any the
/// section does not name after them as the engine holds them.
fn negotiated_send_codecs(
  engine: &[RTCRtpCodecParameters],
  section: &[(u8, CodecArg)],
) -> Vec<serde_json::Value> {
  let in_engine = |pt: u8, c: &CodecArg| {
    engine.iter().any(|e| {
      e.payload_type == pt
        && e.rtp_codec.mime_type.eq_ignore_ascii_case(&c.mime_type)
    })
  };
  let mut out: Vec<serde_json::Value> = section
    .iter()
    .filter(|(pt, c)| in_engine(*pt, c))
    .map(|(pt, c)| section_codec_json(*pt, c))
    .collect();
  for e in engine {
    let listed = section.iter().any(|(pt, c)| {
      *pt == e.payload_type
        && e.rtp_codec.mime_type.eq_ignore_ascii_case(&c.mime_type)
    });
    if !listed {
      out.push(codec_params_json(e));
    }
  }
  out
}

fn codec_params_json(c: &RTCRtpCodecParameters) -> serde_json::Value {
  let mut v = serde_json::to_value(CodecArg::from_codec(&c.rtp_codec))
    .unwrap_or(serde_json::Value::Null);
  if let Some(obj) = v.as_object_mut() {
    obj.insert("payloadType".to_string(), c.payload_type.into());
  }
  v
}

#[cfg(test)]
mod rtp_mtu_tests {
  use super::*;

  // RFC 7941 section 4.2.2: payloads are cut so that the RTP packet, with
  // the extensions the engine adds, stays within the MTU; and within what
  // a reported path carries once SRTP has its tag.
  #[test]
  fn packets_are_cut_for_the_extensions_and_the_path() {
    assert_eq!(rtp_mtu(None, 0), RTP_MTU);
    assert_eq!(rtp_mtu(None, 18), RTP_MTU - 18);
    // A path larger than the default changes nothing.
    assert_eq!(rtp_mtu(Some(1452), 18), RTP_MTU - 18);
    // IPv6's minimum (1280 less IPv6 and UDP: 1232-byte datagrams) still
    // carries the default once SRTP has its tag (1216 >= 1200).
    assert_eq!(rtp_mtu(Some(1232), 18), RTP_MTU - 18);
    // A path just under the default plus the tag cuts below it.
    assert_eq!(rtp_mtu(Some(1200), 18), 1200 - SRTP_MAX_OVERHEAD - 18);
    // IPv4's minimum (576 less IPv4 and UDP).
    assert_eq!(rtp_mtu(Some(548), 18), 548 - SRTP_MAX_OVERHEAD - 18);
    // Never below the floor.
    assert_eq!(rtp_mtu(Some(200), 18), RTP_MTU_FLOOR);
  }

  // A path's estimate only ever goes down (RFC 8201 section 4).
  #[test]
  fn a_path_report_never_raises_the_limit() {
    let mut media = MediaState::default();
    assert_eq!(media.path_datagram_limit, None);
    media.limit_datagrams(1232);
    assert_eq!(media.path_datagram_limit, Some(1232));
    media.limit_datagrams(1400);
    assert_eq!(media.path_datagram_limit, Some(1232));
    media.limit_datagrams(548);
    assert_eq!(media.path_datagram_limit, Some(548));
  }
}

#[cfg(test)]
mod media_stack_tests {
  use rtci::interceptor::GCC_INITIAL_BITRATE;
  use rtci::interceptor::Interceptor;
  use rtci::interceptor::Slot;
  use rtci::peer_connection::configuration::BehaviourProfile;
  use rtci::peer_connection::configuration::media_engine::MediaEngine;

  use super::PacerRefusals;
  use super::media_stack;
  use super::media_stack_for_profile;
  use super::media_stack_with_engine;
  use super::media_stack_with_handles;

  #[test]
  fn default_media_stack_preserves_default_media_chain_and_handles() {
    let (_me, registry, handles) = media_stack_with_handles(None).unwrap();
    // Slot::Pacer and Slot::CongestionControl must stay on rtci's built-in
    // interceptors (not clobbered by legacy FactorPacer).
    let slots = registry.slots();
    let cc_name = slots
      .iter()
      .find(|(slot, _)| *slot == Slot::CongestionControl)
      .map(|(_, name)| name.as_str())
      .expect("CongestionControl slot registered");
    let pacer_name = slots
      .iter()
      .find(|(slot, _)| *slot == Slot::Pacer)
      .map(|(_, name)| name.as_str())
      .expect("Pacer slot registered");
    assert_eq!(cc_name, "CongestionControlInterceptor<Gcc>");
    assert_eq!(pacer_name, "PacerInterceptor");
    // Built chain must use rtci's zero-vtable DefaultMediaChain fast path.
    let built = registry.build();
    assert!(
      built.supports_raw_rtcp_read(),
      "media_stack() must preserve rtci DefaultMediaChain fast path"
    );
    assert_eq!(handles.transports.target_bitrate(), GCC_INITIAL_BITRATE);
  }

  #[test]
  fn chrome_profile_is_not_clobbered() {
    let (me, registry, handles) =
      media_stack_with_handles(Some(BehaviourProfile::Chrome)).unwrap();
    assert_eq!(me.behaviour_profile(), BehaviourProfile::Chrome);
    let slots = registry.slots();
    let cc_name = slots
      .iter()
      .find(|(slot, _)| *slot == Slot::CongestionControl)
      .map(|(_, name)| name.as_str())
      .expect("CongestionControl slot registered");
    let pacer_name = slots
      .iter()
      .find(|(slot, _)| *slot == Slot::Pacer)
      .map(|(_, name)| name.as_str())
      .expect("Pacer slot registered");
    assert_eq!(cc_name, "CongestionControlInterceptor<Gcc>");
    assert_eq!(pacer_name, "PacerInterceptor");
    // Chrome profile disables the RFC 8083 circuit breaker.
    assert!(
      !slots.iter().any(|(slot, _)| *slot == Slot::CircuitBreaker),
      "Chrome profile must keep circuit_breaker disabled"
    );
    assert_eq!(handles.transports.target_bitrate(), GCC_INITIAL_BITRATE);
  }

  #[test]
  fn custom_engine_chrome_profile_is_preserved() {
    let mut me = MediaEngine::for_profile(BehaviourProfile::Chrome);
    me.register_default_codecs().unwrap();
    let (me, registry) = media_stack_with_engine(me).unwrap();
    assert_eq!(me.behaviour_profile(), BehaviourProfile::Chrome);
    let slots = registry.slots();
    assert!(
      slots
        .iter()
        .any(|(slot, name)| *slot == Slot::Pacer && name == "PacerInterceptor")
    );
    assert!(!slots.iter().any(|(slot, _)| *slot == Slot::CircuitBreaker));
  }

  #[test]
  fn rfc_profile_preserves_default_media_chain() {
    let (_me, registry) =
      media_stack_for_profile(BehaviourProfile::Rfc).unwrap();
    assert!(registry.build().supports_raw_rtcp_read());
    let (_me2, registry2) = media_stack().unwrap();
    assert!(registry2.build().supports_raw_rtcp_read());
  }

  #[test]
  fn pacer_refusals_counts_packets_and_bytes() {
    let refusals = PacerRefusals::default();
    assert_eq!(refusals.get(), (0, 0));
    refusals.add_many(3, 3600);
    refusals.add_many(2, 2400);
    assert_eq!(refusals.get(), (5, 6000));
  }
}
