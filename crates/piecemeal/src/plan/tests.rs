use super::Plan;

#[test]
fn similar_names() {
    assert_eq!(
        super::similarity_key("./My_Docs:1/"),
        super::similarity_key("mydocs1")
    );
    let plan = "version: 1\nsources: [data]\nsinks: [public]\n\
                nodes: [v1.2, v13, v1, docs, docs2, a/b, b/a]\n\
                steps: [{add: [[data, v1.2], [v1.2, public]]}]";
    Plan::read(plan.as_bytes()).unwrap();
}
