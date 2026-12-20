fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Compila los proto de LND necesarios para Hold Invoices y pagos
    tonic_build::configure()
        .build_server(false)
        .build_client(true)
        .compile_protos(
            &[
                "proto/lightning.proto",
                "proto/invoices.proto",
                "proto/router.proto",
            ],
            &["proto"],
        )?;
    Ok(())
}
