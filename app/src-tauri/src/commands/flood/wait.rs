//! Telegram operations and trusted RPC wait markers. A wait always has a
//! bounded, non-zero server duration. Network retries are separate.
use grammers_mtsender::InvocationError;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Operation {
    General,
    /// REST knows the direction before parsing the destination field.
    UploadRequest,
    Upload(Option<i64>),
    Download,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Scope {
    Account,
    Send(Option<i64>),
    Upload,
    Download,
}

impl Scope {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Account => "FLOOD_WAIT",
            Self::Send(_) => "SLOWMODE_WAIT",
            Self::Upload | Self::Download => "FLOOD_PREMIUM_WAIT",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Flood,
    Premium,
    Slow,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Wait {
    kind: Kind,
    seconds: u32,
}

impl Wait {
    fn new(name: &str, seconds: u32) -> Option<Self> {
        if seconds == 0 {
            return None;
        }
        let kind = match name {
            "FLOOD_WAIT" => Kind::Flood,
            "FLOOD_PREMIUM_WAIT" => Kind::Premium,
            "SLOWMODE_WAIT" => Kind::Slow,
            _ => return None,
        };
        Some(Self { kind, seconds })
    }

    fn from_invocation(error: &InvocationError) -> Option<Self> {
        match error {
            InvocationError::Rpc(rpc) if rpc.code == 420 => Self::new(&rpc.name, rpc.value?),
            _ => None,
        }
    }

    pub(crate) fn from_error(error: &(dyn std::error::Error + 'static)) -> Option<Self> {
        if let Some(rpc) = error.downcast_ref::<InvocationError>() {
            return Self::from_invocation(rpc);
        }
        // grammers wraps a part's InvocationError in an I/O error for upload_stream.
        let source = error.downcast_ref::<std::io::Error>()?.get_ref()?;
        Self::from_invocation(source.downcast_ref::<InvocationError>()?)
    }

    /// Accept whole wire markers or the exact grammers RPC rendering used
    /// by older readers. A path, title or arbitrary prose cannot set a timer.
    pub(crate) fn parse(error: &str) -> Option<Self> {
        let (name, seconds) = if let Some(rendered) = error
            .strip_prefix("request error: ")
            .unwrap_or(error)
            .strip_prefix("rpc error 420: ")
        {
            let (origin, seconds) = rendered.strip_suffix(')')?.split_once(" (value: ")?;
            let name = match origin.split_once(" caused by ") {
                Some((name, method))
                    if !method.is_empty()
                        && method.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':')
                        }) =>
                {
                    name
                }
                None => origin,
                _ => return None,
            };
            (name, seconds)
        } else {
            error.rsplit_once('_')?
        };
        if seconds.is_empty() || !seconds.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::new(name, seconds.parse().ok()?)
    }

    pub(crate) fn scope(self, operation: Operation) -> Scope {
        match (self.kind, operation) {
            (Kind::Premium, Operation::Upload(_) | Operation::UploadRequest) => Scope::Upload,
            (Kind::Premium, Operation::Download) => Scope::Download,
            (Kind::Slow, Operation::Upload(folder)) => Scope::Send(folder),
            // A legacy call without routing data must be conservative.
            _ => Scope::Account,
        }
    }

    pub(crate) fn marker(self) -> String {
        let name = match self.kind {
            Kind::Flood => "FLOOD_WAIT",
            Kind::Premium => "FLOOD_PREMIUM_WAIT",
            Kind::Slow => "SLOWMODE_WAIT",
        };
        format!("{name}_{}", self.seconds)
    }

    pub(crate) fn deadline(self, now: i64) -> i64 {
        use rand::Rng;
        // u32 seconds always fit as i64 milliseconds. Only jitter is capped.
        let delay = i64::from(self.seconds) * 1_000;
        // Keep the established 10% floor for short waits even once the
        // 20% upper bound reaches six seconds. Longer waits retain a spread.
        let jitter = rand::rng().random_range((delay / 10).min(5_000)..=(delay / 5).min(6_000));
        now.saturating_add(delay).saturating_add(jitter)
    }
}
