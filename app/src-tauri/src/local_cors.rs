use actix_web::http::{header::HeaderValue, Uri};

const DEVELOPMENT_FRONTEND_PORT: u16 = 1420;

pub(crate) fn is_allowed_origin_header(origin: &HeaderValue) -> bool {
    origin.to_str().is_ok_and(is_allowed_origin)
}

fn is_allowed_origin(origin: &str) -> bool {
    if origin == "tauri://localhost" {
        return true;
    }

    let Ok(uri) = origin.parse::<Uri>() else {
        return false;
    };
    let Some(scheme) = uri.scheme_str() else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str().contains('@') || format!("{scheme}://{authority}") != origin {
        return false;
    }
    let host = authority.host();
    let port = authority.port_u16();

    matches!(
        (scheme, host, port),
        ("http", "tauri.localhost", None)
            | ("https", "tauri.localhost", None)
            | ("http", "asset.localhost", None)
            | ("https", "asset.localhost", None)
            | ("http", "localhost", Some(DEVELOPMENT_FRONTEND_PORT))
            | ("http", "127.0.0.1", Some(DEVELOPMENT_FRONTEND_PORT))
    )
}

/// Accept only an explicit loopback authority for the port this listener owns.
pub fn is_allowed_loopback_host(host: &str, expected_port: u16) -> bool {
    let loopback = |name: &str| {
        matches!(name, "127.0.0.1" | "[::1]") || name.eq_ignore_ascii_case("localhost")
    };
    if loopback(host) {
        return expected_port == 80;
    }
    let Some((name, port)) = host.rsplit_once(':') else {
        return false;
    };
    loopback(name)
        && !port.starts_with('0')
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>() == Ok(expected_port)
}

// Outermost on each app, ahead of CORS preflight and authentication. Use the
// wire Host, never the proxy-derived authority from connection_info().
pub(crate) fn guard_host<S, B>(
    request: actix_web::dev::ServiceRequest,
    service: &S,
    port: u16,
) -> impl std::future::Future<
    Output = Result<
        actix_web::dev::ServiceResponse<actix_web::body::EitherBody<B>>,
        actix_web::Error,
    >,
>
where
    S: actix_web::dev::Service<
        actix_web::dev::ServiceRequest,
        Response = actix_web::dev::ServiceResponse<B>,
        Error = actix_web::Error,
    >,
{
    use actix_web::http::{header, StatusCode};
    let mut hosts = request.headers().get_all(header::HOST);
    let valid = hosts
        .next()
        .and_then(|value| value.to_str().ok())
        .is_some_and(|host| {
            is_allowed_loopback_host(host, port)
                && request
                    .uri()
                    .authority()
                    .is_none_or(|authority| authority.as_str().eq_ignore_ascii_case(host))
        })
        && hosts.next().is_none();
    if !valid {
        let response = actix_web::HttpResponse::build(StatusCode::MISDIRECTED_REQUEST).finish();
        futures::future::Either::Left(std::future::ready(Ok(request
            .into_response(response)
            .map_into_right_body())))
    } else {
        let response = service.call(request);
        futures::future::Either::Right(
            async move { response.await.map(|ok| ok.map_into_left_body()) },
        )
    }
}
