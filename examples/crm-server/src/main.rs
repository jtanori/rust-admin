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

    let address = "127.0.0.1:3000";
    println!("🚀 RustAdmin Axum backend listening on http://{address}");
    println!("   ├─ /api/customers   100,000 rows");
    println!("   ├─ /api/products     10,000 SKUs");
    println!("   ├─ /api/orders       50,000 records");
    println!("   ├─ /api/categories   hierarchical tree");
    println!("   ├─ /api/events/live-stream   SSE deltas");
    println!("   └─ /api/health");

    let listener = tokio::net::TcpListener::bind(address)
        .await
        .expect("failed to bind 127.0.0.1:3000");

    axum::serve(listener, app).await.expect("server error");
}
