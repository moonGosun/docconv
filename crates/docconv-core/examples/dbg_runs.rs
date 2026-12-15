use docconv_core::pdf::text::extract;

fn main() {
    let path = std::env::args().nth(1).expect("pdf path");
    let data = std::fs::read(&path).unwrap();
    let pages = extract(&data).unwrap();
    for (index, page) in pages.iter().enumerate() {
        println!(
            "== 第 {} 页 {}x{} 共 {} 段",
            index + 1,
            page.width,
            page.height,
            page.runs.len()
        );
        for run in &page.runs {
            println!(
                "y={:7.2} x={:7.2}..{:7.2} size={:5.2} {:?}",
                run.y, run.x, run.end_x, run.size, run.text
            );
        }
    }
}
