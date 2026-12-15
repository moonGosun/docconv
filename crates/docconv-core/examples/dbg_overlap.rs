use docconv_core::pdf::text::extract;

fn main() {
    let path = std::env::args().nth(1).expect("pdf path");
    let data = std::fs::read(&path).unwrap();
    let pages = extract(&data).unwrap();
    let mut overlaps = 0;
    for (index, page) in pages.iter().enumerate() {
        for (i, a) in page.runs.iter().enumerate() {
            for b in page.runs.iter().skip(i + 1) {
                let dy = (a.y - b.y).abs();
                let min_size = a.size.min(b.size);
                if dy <= 0.5 || dy >= 0.95 * min_size {
                    continue;
                }
                if a.x < b.end_x - 0.5 && b.x < a.end_x - 0.5 {
                    overlaps += 1;
                    if overlaps <= 8 {
                        println!(
                            "第 {} 页行距过小：y={:.1}/{:.1} 间距={:.1} 字号={:.1} {:?} / {:?}",
                            index + 1,
                            a.y,
                            b.y,
                            dy,
                            min_size,
                            a.text,
                            b.text
                        );
                    }
                }
            }
        }
    }
    println!("{path}: {} 页, {overlaps} 处行距过小", pages.len());
}
