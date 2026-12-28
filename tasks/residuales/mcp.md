# Residuales: mcp

Líneas comprobadas en `68b6e25c`.

- P3: `builder_sandbox_config_blocks_pending_file_through_a_folder_link` y `builder_sandbox_config_blocks_renaming_a_folder_above_the_config` fallaron una vez porque la sonda `sandbox_works()` devolvió `false` y pasaron al repetirlas; causa sin determinar (`crates/mcp/src/tests.rs:1178`, `:1248`, `:1267`).
