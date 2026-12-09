mod fence_highlight;
mod file_link;
mod rich_wrap;

#[test]
fn documents_draw_a_long_code_block_as_one_row() {
    use super::*;
    let block = Block::BlockQuote {
        children: vec![
            Block::CodeBlock {
                language: Some("rust".into()),
                code: "line\n".repeat(PART_LINES * 2 + 1),
            },
            Block::CodeBlock {
                language: None,
                code: "next\n".into(),
            },
        ],
    };
    // The transcript virtualizes 24-line pieces; a document keeps each block whole.
    assert_eq!(rows(&block).len(), 4);
    let whole = document_rows(&block);
    assert_eq!(whole.len(), 2);
    assert!(
        matches!(&whole[0].part, Part::Code { lines, .. } if *lines == (0..PART_LINES * 2 + 1))
    );
    assert_eq!(whole[0].quote, 1);
    assert!(matches!(&whole[1].part, Part::Code { lines, .. } if *lines == (0..1)));
}
