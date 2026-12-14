//! Citations: the `[n]` markers in an answer, checked against its evidence set.
//!
//! A marker is `[n]` or a list such as `[1, 3]`. Every number must name an
//! item of the turn's evidence set; the check lists those that do not, and
//! `remove` drops them when the writer's retry still gets them wrong.

use std::ops::Range;

use crate::evidence::Evidence;

/// The markers in `answer`: where each sits and the numbers it cites.
fn markers(answer: &str) -> Vec<(Range<usize>, Vec<i32>)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = answer[from..].find('[').map(|i| from + i) {
        let Some(close) = answer[open..].find(']').map(|i| open + i) else { break };
        let numbers: Option<Vec<i32>> = answer[open + 1..close].split(',').map(|n| n.trim().parse().ok()).collect();
        match numbers {
            Some(numbers) if !numbers.is_empty() => {
                found.push((open..close + 1, numbers));
                from = close + 1;
            }
            _ => from = open + 1,
        }
    }
    found
}

/// Cited numbers that are not in the evidence set, in order, without repeats.
pub fn invalid(answer: &str, evidence: &[Evidence]) -> Vec<i32> {
    let mut invalid = Vec::new();
    for (_, numbers) in markers(answer) {
        for n in numbers {
            if !evidence.iter().any(|e| e.number == n) && !invalid.contains(&n) {
                invalid.push(n);
            }
        }
    }
    invalid
}

/// The answer with every citation of an `invalid` number taken out of its marker.
pub fn remove(answer: &str, invalid: &[i32]) -> String {
    let mut out = String::with_capacity(answer.len());
    let mut last = 0;
    for (range, numbers) in markers(answer) {
        out.push_str(&answer[last..range.start]);
        let kept: Vec<String> = numbers.iter().filter(|n| !invalid.contains(n)).map(|n| n.to_string()).collect();
        if kept.is_empty() {
            // A marker that disappears takes the space before it along.
            out.truncate(out.trim_end_matches(' ').len());
        } else {
            out.push_str(&format!("[{}]", kept.join(", ")));
        }
        last = range.end;
    }
    out.push_str(&answer[last..]);
    out
}

/// The answer without any citation markers, as later turns read it.
pub fn strip(answer: &str) -> String {
    let all: Vec<i32> = markers(answer).into_iter().flat_map(|(_, numbers)| numbers).collect();
    remove(answer, &all)
}

/// The answer as HTML: text escaped, each cited number a link that opens the viewer at it.
pub fn render(answer: &str, evidence: &[Evidence]) -> String {
    rewrite(&escape(answer), |numbers| {
        numbers
            .iter()
            .map(|n| match evidence.iter().find(|e| e.number == *n).and_then(Evidence::href) {
                Some(href) => format!(r#"<a href="{}" class="citation">[{n}]</a>"#, escape(&href)),
                None => format!("[{n}]"),
            })
            .collect()
    })
}

/// The evidence the answer cites, in evidence order.
pub fn cited(answer: &str, evidence: &[Evidence]) -> Vec<Evidence> {
    let numbers: Vec<i32> = markers(answer).into_iter().flat_map(|(_, numbers)| numbers).collect();
    evidence.iter().filter(|e| numbers.contains(&e.number)).cloned().collect()
}

fn rewrite(answer: &str, replace: impl Fn(&[i32]) -> String) -> String {
    let mut out = String::with_capacity(answer.len());
    let mut last = 0;
    for (range, numbers) in markers(answer) {
        out.push_str(&answer[last..range.start]);
        out.push_str(&replace(&numbers));
        last = range.end;
    }
    out.push_str(&answer[last..]);
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn evidence(numbers: &[i32]) -> Vec<Evidence> {
        numbers
            .iter()
            .map(|&number| Evidence {
                number,
                kind: "passage".into(),
                document_id: Some(Uuid::nil()),
                passage_id: Some(Uuid::nil()),
                title: "report.pdf".into(),
                page: Some(1),
                url: None,
                text: "text".into(),
            })
            .collect()
    }

    #[test]
    fn finds_citations_outside_the_evidence_set() {
        let answer = "Plots were wet [1]. Spring visits [2, 7]. Again [7][9]. Not a marker: [see above], arr[0x].";
        assert_eq!(invalid(answer, &evidence(&[1, 2])), [7, 9]);
        assert!(invalid("Grounded [1, 2].", &evidence(&[1, 2])).is_empty());
    }

    #[test]
    fn lists_only_the_evidence_actually_cited() {
        let cited: Vec<i32> = cited("Wet [11] and [2, 3].", &evidence(&[1, 2, 3, 11])).iter().map(|e| e.number).collect();
        assert_eq!(cited, [2, 3, 11]);
    }

    #[test]
    fn removes_only_the_invalid_numbers() {
        assert_eq!(remove("Wet [1]. Spring [2, 7]. Again [7].", &[7]), "Wet [1]. Spring [2]. Again.");
        assert_eq!(remove("Keep this , and that . Gone [7]\nNext", &[7]), "Keep this , and that . Gone\nNext");
    }

    #[test]
    fn renders_escaped_text_with_links_to_the_viewer() {
        let html = render("A < B [1]", &evidence(&[1]));
        assert_eq!(html, format!(r#"A &lt; B <a href="/documents/{0}/view?passage={0}" class="citation">[1]</a>"#, Uuid::nil()));
        let mut web = evidence(&[1, 2]);
        (web[0].url, web[1].url) = (Some(r#"https://example.org/?a="b"&c"#.into()), Some("javascript:alert(1)".into()));
        let html = render("[1] [2]", &web);
        assert_eq!(html, r#"<a href="https://example.org/?a=&quot;b&quot;&amp;c" class="citation">[1]</a> [2]"#, "web URLs are escaped, and only http(s) links");
    }
}
