// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Scenes are made by nodes: they cannot be set on an input, where a
//! document could not keep them.

use std::sync::Arc;

use livspeil_graph::{Graph, GraphError};
use livspeil_node_api::{NodeRegistry, PortType, Scene, Value};
use livspeil_nodes_core::register_all;

#[test]
fn a_scene_cannot_be_set_on_an_input() {
    let mut registry = NodeRegistry::new();
    register_all(&mut registry).unwrap();
    let mut graph = Graph::new(Arc::new(registry));
    let merge = graph.add_node("core.scene.merge@1", "merge").unwrap();
    let before = graph.snapshot();
    let refused = graph.set_input(merge, "a", Value::Scene(Scene::default()));
    assert_eq!(refused, Err(GraphError::ComputedOnly(PortType::Scene)));
    assert_eq!(graph.snapshot(), before);
}
