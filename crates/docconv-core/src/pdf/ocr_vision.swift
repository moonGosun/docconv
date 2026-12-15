import Foundation
import PDFKit
import Vision
import AppKit

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

let args = CommandLine.arguments
guard args.count >= 3 else {
    fail("usage: docconv-ocr <input.pdf> <output-dir>")
}
let inputURL = URL(fileURLWithPath: args[1])
let outDir = URL(fileURLWithPath: args[2], isDirectory: true)
do {
    try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)
} catch {
    fail("无法创建输出目录：\(error)")
}
guard let pdf = PDFDocument(url: inputURL) else {
    fail("无法打开 PDF：\(args[1])")
}

var pages: [[String: Any]] = []
let languages = ["zh-Hans", "zh-Hant", "en-US"]

for index in 0..<pdf.pageCount {
    guard let page = pdf.page(at: index) else { continue }
    let bounds = page.bounds(for: .mediaBox)
    let rotated = page.rotation % 180 != 0
    let pageWidth = rotated ? bounds.height : bounds.width
    let pageHeight = rotated ? bounds.width : bounds.height
    let scale = min(3.0, 2400.0 / max(pageWidth, pageHeight))
    let target = CGSize(
        width: max(1, (pageWidth * scale).rounded()),
        height: max(1, (pageHeight * scale).rounded())
    )
    let image = page.thumbnail(of: target, for: .mediaBox)
    guard let cgImage = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
        fail("无法渲染第 \(index + 1) 页")
    }

    let representation = NSBitmapImageRep(cgImage: cgImage)
    let fileName = String(format: "page-%03d.jpg", index + 1)
    guard let jpeg = representation.representation(using: .jpeg, properties: [.compressionFactor: 0.9]) else {
        fail("无法编码第 \(index + 1) 页")
    }
    do {
        try jpeg.write(to: outDir.appendingPathComponent(fileName))
    } catch {
        fail("无法写入第 \(index + 1) 页图片：\(error)")
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    request.recognitionLanguages = languages
    if #available(macOS 13.0, *) {
        request.automaticallyDetectsLanguage = true
    }
    let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
    do {
        try handler.perform([request])
    } catch {
        fail("第 \(index + 1) 页 OCR 失败：\(error)")
    }

    var lines: [[String: Any]] = []
    for observation in request.results ?? [] {
        guard let candidate = observation.topCandidates(1).first else { continue }
        let text = candidate.string.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { continue }
        let box = observation.boundingBox
        lines.append([
            "text": text,
            "x": box.origin.x,
            "y": box.origin.y,
            "w": box.size.width,
            "h": box.size.height,
            "confidence": candidate.confidence,
        ])
    }
    pages.append([
        "width": pageWidth,
        "height": pageHeight,
        "image": fileName,
        "lines": lines,
    ])
}

let payload: [String: Any] = ["pages": pages]
let data = try JSONSerialization.data(withJSONObject: payload, options: [])
FileHandle.standardOutput.write(data)
