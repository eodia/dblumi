//! SMTP, as `src/api/src/lib/mailer.ts` (nodemailer): implicit TLS on 465,
//! STARTTLS when the server offers it otherwise.

use lettre::{
    message::{header::ContentType, MultiPart, SinglePart},
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};

use crate::Config;

pub async fn send(config: &Config, to: &str, subject: &str, html: String, text: String) -> Result<(), String> {
    let (Some(host), Some(from)) = (&config.smtp_host, &config.smtp_from) else {
        return Err("SMTP is not configured".into());
    };
    let tls_params = TlsParameters::new(host.clone()).map_err(|e| e.to_string())?;
    let tls = if config.smtp_port == 465 { Tls::Wrapper(tls_params) } else { Tls::Opportunistic(tls_params) };
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(config.smtp_port).tls(tls);
    if let Some(user) = &config.smtp_user {
        builder = builder.credentials(Credentials::new(user.clone(), config.smtp_pass.clone().unwrap_or_default()));
    }
    let message = Message::builder()
        .from(from.parse().map_err(|e| format!("SMTP_FROM: {e}"))?)
        .to(to.parse().map_err(|e| format!("recipient: {e}"))?)
        .subject(subject)
        .multipart(
            MultiPart::alternative()
                .singlepart(SinglePart::builder().header(ContentType::TEXT_PLAIN).body(text))
                .singlepart(SinglePart::builder().header(ContentType::TEXT_HTML).body(html)),
        )
        .map_err(|e| e.to_string())?;
    builder.build().send(message).await.map(|_| ()).map_err(|e| e.to_string())
}
