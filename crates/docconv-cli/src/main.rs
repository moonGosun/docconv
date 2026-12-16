use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => docconv_cli::server::serve(&args[1..]),
        Some("typ") => typ(&args[1..]),
        Some("docx2pdf") => docx2pdf(&args[1..]),
        Some("docx2typ") => docx2typ(&args[1..]),
        Some("xlsx2pdf") => xlsx2pdf(&args[1..]),
        Some("xlsx2typ") => xlsx2typ(&args[1..]),
        Some("pptx2pdf") => pptx2pdf(&args[1..]),
        Some("pptx2typ") => pptx2typ(&args[1..]),
        Some("pdf2docx") => pdf2docx(&args[1..]),
        Some("pdf2img") => pdf2img(&args[1..]),
        Some("pdf-merge") => pdf_merge(&args[1..]),
        Some("pdf-extract") => pdf_extract(&args[1..]),
        _ => {
            eprintln!("用法：\n  docconv-cli serve [--port 7878] [--no-open]\n  docconv-cli docx2pdf <输入.docx> <输出.pdf>\n  docconv-cli docx2typ <输入.docx> <输出.typ>\n  docconv-cli xlsx2pdf <输入.xlsx> <输出.pdf>\n  docconv-cli xlsx2typ <输入.xlsx> <输出.typ>\n  docconv-cli pptx2pdf <输入.pptx> <输出.pdf>\n  docconv-cli pptx2typ <输入.pptx> <输出.typ>\n  docconv-cli pdf2docx <输入.pdf> <输出.docx> [--layout visual|editable]\n  docconv-cli pdf2img <输入.pdf> <输出目录> [--dpi 300] [--format png|jpg] [--quality 92] [--pages 1-3,5]\n  docconv-cli pdf-merge <输出.pdf> <输入1.pdf> <输入2.pdf> ...\n  docconv-cli pdf-extract <输入.pdf> <输出.pdf> <页码，如 1-3,5>\n  docconv-cli typ <输入.typ> <输出.pdf>");
            Ok(())
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("错误：{err}");
            ExitCode::FAILURE
        }
    }
}

fn docx2pdf(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli docx2pdf <输入.docx> <输出.pdf>".into(),
        ));
    };

    let pdf = docconv_core::convert::docx_to_pdf(Path::new(input))?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}

fn docx2typ(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli docx2typ <输入.docx> <输出.typ>".into(),
        ));
    };

    let markup = docconv_core::convert::docx_to_markup(Path::new(input))?;
    std::fs::write(output, markup)?;
    println!("已写入 {output}");
    Ok(())
}

fn xlsx2pdf(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli xlsx2pdf <输入.xlsx> <输出.pdf>".into(),
        ));
    };

    let pdf = docconv_core::convert::xlsx_to_pdf(Path::new(input))?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}

fn xlsx2typ(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli xlsx2typ <输入.xlsx> <输出.typ>".into(),
        ));
    };

    let markup = docconv_core::convert::xlsx_to_markup(Path::new(input))?;
    std::fs::write(output, markup)?;
    println!("已写入 {output}");
    Ok(())
}

fn pptx2pdf(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli pptx2pdf <输入.pptx> <输出.pdf>".into(),
        ));
    };

    let pdf = docconv_core::convert::pptx_to_pdf(Path::new(input))?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}

fn pptx2typ(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli pptx2typ <输入.pptx> <输出.typ>".into(),
        ));
    };

    let markup = docconv_core::convert::pptx_to_markup(Path::new(input))?;
    std::fs::write(output, markup)?;
    println!("已写入 {output}");
    Ok(())
}

fn pdf2docx(args: &[String]) -> docconv_core::Result<()> {
    use docconv_core::Error::Other;

    const USAGE: &str = "用法：docconv-cli pdf2docx <输入.pdf> <输出.docx> [--layout visual|editable]";
    let Some((input, rest)) = args.split_first() else {
        return Err(Other(USAGE.into()));
    };
    let Some((output, flags)) = rest.split_first() else {
        return Err(Other(USAGE.into()));
    };
    let mut layout = "editable";
    let mut index = 0usize;
    while index < flags.len() {
        match flags[index].as_str() {
            "--layout" => {
                let raw = flags
                    .get(index + 1)
                    .ok_or_else(|| Other(format!("参数 --layout 缺少取值\n{USAGE}")))?;
                layout = raw;
                index += 2;
            }
            other => return Err(Other(format!("未知参数：{other}\n{USAGE}"))),
        }
    }
    if !matches!(layout, "visual" | "editable") {
        return Err(Other(format!("版式无效：{layout}\n{USAGE}")));
    }

    let data = std::fs::read(input)?;
    let docx = if layout == "visual" {
        docconv_core::convert::pdf_bytes_to_visual_docx(&data)?
    } else {
        docconv_core::convert::pdf_bytes_to_docx(&data)?
    };
    std::fs::write(output, docx)?;
    println!("已写入 {output}");
    Ok(())
}

fn pdf2img(args: &[String]) -> docconv_core::Result<()> {
    const USAGE: &str = "用法：docconv-cli pdf2img <输入.pdf> <输出目录> [--dpi 300] [--format png|jpg] [--quality 92] [--pages 1-3,5]";
    let Some((input, rest)) = args.split_first() else {
        return Err(docconv_core::Error::Other(USAGE.into()));
    };
    let Some((output_dir, flags)) = rest.split_first() else {
        return Err(docconv_core::Error::Other(USAGE.into()));
    };

    let mut options = docconv_core::pdf::images::PdfImageOptions::default();
    let mut index = 0usize;
    while index < flags.len() {
        let flag = flags[index].as_str();
        let value = |index: usize| -> docconv_core::Result<&String> {
            flags
                .get(index + 1)
                .ok_or_else(|| docconv_core::Error::Other(format!("参数 {flag} 缺少取值\n{USAGE}")))
        };
        match flag {
            "--dpi" => {
                let raw = value(index)?;
                options.dpi = raw.parse::<f32>().map_err(|_| {
                    docconv_core::Error::Other(format!("分辨率无效：{raw}\n{USAGE}"))
                })?;
            }
            "--format" => {
                options.format = docconv_core::pdf::images::PdfImageFormat::parse(value(index)?)?;
            }
            "--quality" => {
                let raw = value(index)?;
                options.quality = raw.parse::<u8>().map_err(|_| {
                    docconv_core::Error::Other(format!("图片质量无效：{raw}\n{USAGE}"))
                })?;
            }
            "--pages" => {
                options.pages = Some(value(index)?.clone());
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => {
                return Err(docconv_core::Error::Other(format!(
                    "未知参数：{other}\n{USAGE}"
                )));
            }
        }
        index += 2;
    }

    let data = std::fs::read(input)?;
    let images = docconv_core::pdf::images::pdf_to_images(&data, &options)?;
    std::fs::create_dir_all(output_dir)?;
    let stem = Path::new(input)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("output");
    for (index, image) in images.iter().enumerate() {
        let path = Path::new(output_dir).join(format!(
            "{stem}-page-{:0>3}.{}",
            index + 1,
            image.format.extension()
        ));
        std::fs::write(&path, &image.bytes)?;
        println!(
            "已写入 {}（{}×{}，{:.0} DPI）",
            path.display(),
            image.width_px,
            image.height_px,
            options.dpi
        );
    }
    Ok(())
}

fn pdf_merge(args: &[String]) -> docconv_core::Result<()> {
    let Some((output, inputs)) = args.split_first() else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli pdf-merge <输出.pdf> <输入1.pdf> <输入2.pdf> ...".into(),
        ));
    };
    if inputs.is_empty() {
        return Err(docconv_core::Error::Other("至少需要一份输入 PDF".into()));
    }

    let files: Vec<Vec<u8>> = inputs
        .iter()
        .map(std::fs::read)
        .collect::<std::io::Result<_>>()?;
    let refs: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
    let pdf = docconv_core::pdf::merge(&refs)?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}

fn pdf_extract(args: &[String]) -> docconv_core::Result<()> {
    let [input, output, spec] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli pdf-extract <输入.pdf> <输出.pdf> <页码，如 1-3,5>".into(),
        ));
    };

    let data = std::fs::read(input)?;
    let pdf = docconv_core::pdf::extract_pages(&data, spec)?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}

fn typ(args: &[String]) -> docconv_core::Result<()> {
    let [input, output] = args else {
        return Err(docconv_core::Error::Other(
            "用法：docconv-cli typ <输入.typ> <输出.pdf>".into(),
        ));
    };

    let markup = std::fs::read_to_string(input)?;
    let pdf = docconv_core::render::compile_to_pdf(&markup, Vec::new())?;
    std::fs::write(output, pdf)?;
    println!("已写入 {output}");
    Ok(())
}
