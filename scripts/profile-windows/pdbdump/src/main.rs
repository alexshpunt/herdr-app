use pdb::{FallibleIterator, SymbolData, PDB};
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let file = std::fs::File::open(&args[1]).unwrap();
    let mut pdb = PDB::open(file).unwrap();
    let address_map = pdb.address_map().unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(&args[2]).unwrap());
    let mut rows: Vec<(u32, u32, String)> = Vec::new();
    let dbi = pdb.debug_information().unwrap();
    let mut modules = dbi.modules().unwrap();
    while let Some(module) = modules.next().unwrap() {
        let info = match pdb.module_info(&module) {
            Ok(Some(i)) => i,
            _ => continue,
        };
        let mut symbols = info.symbols().unwrap();
        while let Some(symbol) = symbols.next().unwrap_or(None) {
            if let Ok(SymbolData::Procedure(p)) = symbol.parse() {
                if let Some(rva) = p.offset.to_rva(&address_map) {
                    rows.push((
                        rva.0,
                        p.len,
                        rustc_demangle::demangle(&p.name.to_string()).to_string(),
                    ));
                }
            }
        }
    }
    let globals = pdb.global_symbols().unwrap();
    let mut it = globals.iter();
    while let Some(symbol) = it.next().unwrap_or(None) {
        if let Ok(SymbolData::Public(p)) = symbol.parse() {
            if let Some(rva) = p.offset.to_rva(&address_map) {
                rows.push((
                    rva.0,
                    0,
                    rustc_demangle::demangle(&p.name.to_string()).to_string(),
                ));
            }
        }
    }
    rows.sort();
    for (rva, len, name) in rows {
        writeln!(out, "{}\t{}\t{}", rva, len, name).unwrap();
    }
}
