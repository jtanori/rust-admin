//! Axum backend for the Rust-Admin CRM demo.
//!
//! Serves 160,000 seeded records across four resources, with search, sorting,
//! pagination, RBAC enforcement, chaos injection and SSE delta broadcasting.

use admin_axum::AdminAxumRouter;
use crm_shared::*;

#[tokio::main]
async fn main() {
    let customers: Vec<Customer> = seed_customers(100_000);
    let products: Vec<Product> = seed_products(10_000);
    let orders: Vec<Order> = seed_orders(50_000);
    let categories: Vec<Category> = seed_categories();
    // <admin:seeds>

    let app = AdminAxumRouter::new()
        .register_resource(customers)
        .register_resource(products)
        .register_resource(orders)
        .register_resource(categories)
        // <admin:registrations>
        .with_live_stream()
        .into_router();

    // `localhost` resolves to ::1 first on macOS and some Linux setups, while
    // browsers may not fall back to IPv4. Listen on both loopback addresses so
    // http://localhost:3000 and http://127.0.0.1:3000 both work.
    //
    // PORT moves the demo off 3000, which the measurement script uses so it can
    // benchmark without touching a developer's running server.
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    let ipv4 = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .unwrap_or_else(|error| panic!("failed to bind 127.0.0.1:{port}: {error}"));
    let ipv6 = tokio::net::TcpListener::bind(format!("[::1]:{port}"))
        .await
        .ok();

    println!("🚀 RustAdmin Axum backend listening on http://localhost:{port}");
    println!("   ├─ /api/customers   100,000 rows");
    println!("   ├─ /api/products     10,000 SKUs");
    println!("   ├─ /api/orders       50,000 records");
    println!("   ├─ /api/categories   hierarchical tree");
    println!("   ├─ /api/events/live-stream   SSE deltas");
    println!("   └─ /api/health");

    let ipv4_app = app.clone();
    let ipv4_server = tokio::spawn(async move { axum::serve(ipv4, ipv4_app).await });

    match ipv6 {
        Some(listener) => {
            println!("   (also listening on [::1]:{port} for IPv6 localhost)");
            let ipv6_server = tokio::spawn(async move { axum::serve(listener, app).await });
            let (v4, v6) = tokio::join!(ipv4_server, ipv6_server);
            if let Ok(Err(error)) = v4 {
                eprintln!("IPv4 server error: {error}");
            }
            if let Ok(Err(error)) = v6 {
                eprintln!("IPv6 server error: {error}");
            }
        }
        None => {
            if let Ok(Err(error)) = ipv4_server.await {
                eprintln!("server error: {error}");
            }
        }
    }
}
