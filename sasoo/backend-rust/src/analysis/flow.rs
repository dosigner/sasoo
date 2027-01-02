//! How the recipe steps connect. The recipe stage reports it and the method diagram draws it.
use crate::types::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;

pub const MAX_STEPS: usize = 16;
const MAX_EDGES: usize = 32;

/// Appended to the recipe instruction. Rule numbers refer to that instruction.
pub const INSTRUCTION: &str = r#"
flow(단계 사이의 연결 관계, nodes와 edges):
- nodes: steps의 처음 16개를 하나씩 맡아. step은 1부터 시작하는 steps의 순번이야. title은 20자 이내의 짧은 이름이야.
  group은 함께 묶이는 단계들의 구역 이름이고, 묶을 것이 없으면 빈 문자열이야. inputs와 outputs에는 그 단계가 받는 것과
  내보내는 것을, parameters에는 그 단계가 쓰는 parameters의 name을 그대로 적어.
  source_tag, evidence_quote, evidence_page는 그 단계의 근거이고 3번과 7~11번 규칙을 따라.
- edges: 한 단계의 결과를 다른 단계가 쓰거나, 한 단계가 끝나야 다른 단계를 할 수 있을 때 넣어. from과 to는 step 순번이고
  label은 전달되는 것의 짧은 이름이야(없으면 빈 문자열). 앞 단계로 돌아가는 반복은 kind를 feedback으로, 나머지는 flow로 써.
- 갈라지고 합쳐지는 곳을 그대로 나타내. 순서가 없는 단계를 한 줄로 잇지 말고, 원문에 없는 갈래를 만들지 마."#;

/// Added to the stage schema as an optional field, so an answer without it stays valid.
pub fn schema() -> Json {
    let text = json!({"type":"string"});
    let list = json!({"type":"array","items":{"type":"string"}});
    json!({"type":"object","properties":{
        "nodes":{"type":"array","maxItems":MAX_STEPS,"items":{"type":"object","properties":{
            "step":{"type":"integer"},"title":text,"group":text,"inputs":list,"outputs":list,"parameters":list,
            "source_tag":{"type":"string","enum":["explicit","inferred"]},
            "evidence_quote":text,"evidence_page":{"type":"integer"}},
            "required":["step","title","group","inputs","outputs","source_tag"]}},
        "edges":{"type":"array","maxItems":MAX_EDGES,"items":{"type":"object","properties":{
            "from":{"type":"integer"},"to":{"type":"integer"},"label":text,
            "kind":{"type":"string","enum":["flow","feedback"]}},
            "required":["from","to","label","kind"]}}},
        "required":["nodes","edges"]})
}

#[derive(Deserialize)]
pub struct Flow {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Deserialize)]
pub struct Node {
    pub step: usize,
    pub title: String,
    pub group: String,
    #[serde(rename = "inputs")]
    _inputs: Vec<String>,
    #[serde(rename = "outputs")]
    _outputs: Vec<String>,
}

#[derive(Deserialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub kind: String,
}

impl Flow {
    /// Return the relations only if every one refers to a saved step.
    pub fn read(recipe: &Json) -> Option<Self> {
        let flow = Self::deserialize(recipe.get("flow")?).ok()?;
        let steps = 1..=recipe["steps"].as_array()?.len().min(MAX_STEPS);
        let mut seen = HashSet::new();
        let nodes = flow
            .nodes
            .iter()
            .all(|n| steps.contains(&n.step) && seen.insert(n.step));
        let mut seen = HashSet::new();
        let edges = flow.edges.iter().all(|e| {
            steps.contains(&e.from)
                && steps.contains(&e.to)
                && e.from != e.to
                && matches!(e.kind.as_str(), "flow" | "feedback")
                && seen.insert((e.from, e.to))
        });
        (nodes && edges && !flow.edges.is_empty() && flow.edges.len() <= MAX_EDGES).then_some(flow)
    }
}

/// The relations are optional. Drop a bad answer instead of failing a paid recipe.
pub fn drop_invalid(recipe: &mut Json) {
    if recipe.get("flow").is_some()
        && Flow::read(recipe).is_none()
        && let Some(fields) = recipe.as_object_mut()
    {
        fields.remove("flow");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_relation_is_dropped_and_the_recipe_stays() {
        let node = json!({"step":1,"title":"a","group":"","inputs":[],"outputs":[],"source_tag":"explicit"});
        let edge =
            |from: i64, to: i64, kind: &str| json!({"from":from,"to":to,"label":"","kind":kind});
        let recipe = |nodes: Vec<&Json>, edges: Vec<Json>| json!({"title":"t","steps":["a","b"],"flow":{"nodes":nodes,"edges":edges}});
        let mut good = recipe(
            vec![&node],
            vec![edge(1, 2, "flow"), edge(2, 1, "feedback")],
        );
        let before = good.clone();
        drop_invalid(&mut good);
        assert_eq!(good, before);
        for mut bad in [
            recipe(vec![&node], vec![]),
            recipe(vec![&node, &node], vec![edge(1, 2, "flow")]),
            recipe(vec![&node], vec![edge(1, 3, "flow")]),
            recipe(vec![&node], vec![edge(0, 1, "flow")]),
            recipe(vec![&node], vec![edge(-1, 1, "flow")]),
            recipe(vec![&node], vec![edge(1, 1, "feedback")]),
            recipe(vec![&node], vec![edge(1, 2, "other")]),
            recipe(vec![&node], vec![edge(1, 2, "flow"), edge(1, 2, "flow")]),
            json!({"title":"t","steps":["a","b"],"flow":"text"}),
        ] {
            drop_invalid(&mut bad);
            assert_eq!(bad, json!({"title":"t","steps":["a","b"]}));
        }
    }
}
