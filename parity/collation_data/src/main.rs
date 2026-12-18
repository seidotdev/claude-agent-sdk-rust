use icu_provider::prelude::{icu_locale_core::langid, DataMarker};
use icu_provider_export::{blob_exporter::BlobExporter, prelude::*};
use icu_provider_source::{CollationRootHan, SourceDataProvider};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let source = SourceDataProvider::new_custom()
        .with_icuexport(Path::new(&args[1]))
        .unwrap()
        .with_collation_root_han(CollationRootHan::Unihan);
    let mut markers = icu_collator::provider::MARKERS.to_vec();
    markers.push(icu_normalizer::provider::NormalizerNfdDataV1::INFO);
    markers.push(icu_normalizer::provider::NormalizerNfdTablesV1::INFO);
    let out = std::fs::File::create(&args[2]).unwrap();
    ExportDriver::new(
        [DataLocaleFamily::single(langid!("und").into())],
        DeduplicationStrategy::None.into(),
        LocaleFallbacker::new_without_data(),
    )
    .with_markers(markers)
    .export(&source, BlobExporter::new_with_sink(Box::new(out)))
    .unwrap();
}
