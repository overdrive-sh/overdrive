//! The wire change of the delete surface (DDD-4, OQ-3): the generated `OpenAPI`
//! document carries no `routes` property on the delete response or on the
//! delete `accepted` event. A pure function over the library surface; no
//! server. Contract shape: pure-function.

use overdrive_control_plane::openapi as openapi_lib;
use overdrive_testing::placement;

placement!(host_pure);

/// The lines of the schema named `schema` under `components.schemas`: from its
/// four-space-indented key to the next four-space-indented key.
fn schema_block(yaml: &str, schema: &str) -> Vec<String> {
    let header = format!("    {schema}:");
    let mut lines = yaml.lines().skip_while(|line| *line != header);
    let first = lines.next().unwrap_or_else(|| panic!("the document defines schema {schema}"));
    let mut block = vec![first.to_owned()];
    for line in lines {
        let top_level_key = line.starts_with("    ") && !line.starts_with("     ");
        if top_level_key {
            break;
        }
        block.push(line.to_owned());
    }
    block
}

/// Given the generated `OpenAPI` document
/// When the delete response and event schemas are read
/// Then neither names a `routes` property: the field is removed in a single cut.
#[test]
#[should_panic(expected = "carries no `routes` property after the feature")]
fn the_delete_response_and_event_schemas_carry_no_routes_property() {
    let yaml = openapi_lib::generate_yaml().expect("generate_yaml succeeds");
    for schema in ["DeleteWorkloadResponse", "DeleteEvent"] {
        let block = schema_block(&yaml, schema);
        assert!(
            !block.iter().any(|line| line.trim() == "routes:" || line.trim() == "- routes"),
            "the {schema} schema carries no `routes` property after the feature (it names Routes today):\n{}",
            block.join("\n")
        );
    }
}
