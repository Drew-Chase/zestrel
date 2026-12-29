use zestrel_server_lib as server;

const USAGE: &str = "\
zestrel_server           run the API
zestrel_server version   print the version";

#[actix_web::main]
async fn main() -> color_eyre::Result<()> {
	dotenvy::dotenv().ok();
	let args: Vec<String> = std::env::args().skip(1).collect();
	match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
		[] => server::run().await,
		["version"] => {
			println!("{}", server::VERSION);
			Ok(())
		}
		_ => {
			eprintln!("{USAGE}");
			std::process::exit(2);
		}
	}
}
