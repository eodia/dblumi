//! `/api/docs`: the OpenAPI document and the Swagger UI page. Both routes
//! are public.
//!
//! The OpenAPI document is static (version `1.0.0`, server `/`), embedded
//! byte for byte from `assets/openapi.json` — the document the Node API of
//! 0.2.x served. Edit that file directly when a route changes; it must stay
//! valid JSON on a single line, without a trailing newline.

use axum::{
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use dblumi_base::AppState;

/// The OpenAPI document, as served by Node.
pub const OPENAPI_JSON: &str = include_str!("../assets/openapi.json");

/// The page rendered by `swaggerUI({ url: '/api/docs/openapi.json' })` of
/// `@hono/swagger-ui` 0.5 (assets from jsDelivr), whitespace included.
pub const SWAGGER_HTML: &str = r#"
      <!doctype html>
      <html lang="en">
        <head>
          <meta charset="utf-8" />
          <meta name="viewport" content="width=device-width, initial-scale=1" />
          <meta name="description" content="SwaggerUI" />
          <title>SwaggerUI</title>
        </head>
        <body>
          
    <div>
      <div id="swagger-ui"></div>
      <link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist/swagger-ui.css" />
      <script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist/swagger-ui-bundle.js" crossorigin="anonymous"></script>
      <script>
        window.onload = () => {
          window.ui = SwaggerUIBundle({
            dom_id: '#swagger-ui',url: '/api/docs/openapi.json',
          })
        }
      </script>
    </div>
  
        </body>
      </html>
    "#;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/docs/openapi.json", get(openapi))
        .route("/api/docs", get(swagger_ui))
}

async fn openapi() -> Response {
    ([(header::CONTENT_TYPE, "application/json")], OPENAPI_JSON).into_response()
}

async fn swagger_ui() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=UTF-8")], SWAGGER_HTML).into_response()
}
