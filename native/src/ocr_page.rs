//! Parse the exact line-level PAGE form produced by the bundled Tesseract engine.
//! Do not use the duplicate TextRegion/TextEquiv or send XML or positions upstream.
use roxmltree::{Document, Node, ParsingOptions};
const NS: &str = "http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15";
const BAD: &str = "Tesseract trả kết quả dòng tiếng Hàn không hợp lệ.";
type Row = ([i32; 4], String);

fn elements<'a,'d: 'a>(n: Node<'a,'d>, tag: &'static str)
    -> impl Iterator<Item=Node<'a,'d>> {
    n.children().filter(move |x| x.has_tag_name((NS,tag)))
}
fn one<'a,'d: 'a>(n: Node<'a,'d>, tag: &'static str) -> Result<Node<'a,'d>,String> {
    let mut children=elements(n,tag);
    let first=children.next().ok_or(BAD)?;
    if children.next().is_some() { return Err(BAD.into()); }
    Ok(first)
}

pub(crate) fn lines(bytes: &[u8], width: u32, height: u32) -> Result<Vec<Row>,String> {
    if bytes.len()>512*1024 || width==0 || height==0 || width>8192 || height>8192 {
        return Err(BAD.into());
    }
    let xml=std::str::from_utf8(bytes).map_err(|_|BAD)?;
    if xml.contains("<!DOCTYPE") {return Err(BAD.into());}
    let doc=Document::parse_with_options(xml,ParsingOptions{allow_dtd:false,nodes_limit:32768})
        .map_err(|_|BAD)?;
    let root=doc.root_element();
    if !root.has_tag_name((NS,"PcGts")) {return Err(BAD.into());}
    let page=one(root,"Page")?;
    let dim=|attr| page.attribute(attr).and_then(|v|v.parse::<u32>().ok());
    if dim("imageWidth")!=Some(width) || dim("imageHeight")!=Some(height) {return Err(BAD.into());}
    let (mut rows,mut total,mut seen)=(Vec::new(),0,0);
    for region in elements(page,"TextRegion") {
        for line in elements(region,"TextLine") {
            seen+=1; if seen>256 {return Err(BAD.into());}
            let eq=one(line,"TextEquiv")?;
            let confidence=eq.attribute("conf").and_then(|v|v.parse::<f32>().ok()).ok_or(BAD)?;
            if !(0.0..=1.0).contains(&confidence) {return Err(BAD.into());}
            if confidence<0.25 {continue;}
            let unicode=one(eq,"Unicode")?;
            if unicode.children().any(|n|n.is_element()) {return Err(BAD.into());}
            let text=unicode.text().unwrap_or("").trim();
            if text.is_empty() {continue;}
            if text.chars().any(|c| c.is_control() || matches!(c,'\u{061c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'|'\u{2066}'..='\u{2069}'|'\u{feff}'|'\u{fffd}')) {return Err(BAD.into());}
            let count=text.chars().count(); total+=count;
            if count>4096 || total>12_000 {return Err(BAD.into());}
            let coords=one(line,"Coords")?.attribute("points").ok_or(BAD)?;
            let (mut l,mut t,mut r,mut b,mut n)=(width as i32,height as i32,0,0,0);
            for p in coords.split_ascii_whitespace() {
                let (x,y)=p.split_once(',').ok_or(BAD)?;
                let x=x.parse::<i32>().map_err(|_|BAD)?; let y=y.parse::<i32>().map_err(|_|BAD)?;
                n+=1;
                if n>64 || !(0..=width as i32).contains(&x) || !(0..=height as i32).contains(&y) {return Err(BAD.into());}
                l=l.min(x); t=t.min(y); r=r.max(x); b=b.max(y);
            }
            if n<3 || r<=l || b<=t {return Err(BAD.into());}
            rows.push(([l,t,r,b],text.to_owned()));
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn xml() -> String {format!(r#"<PcGts xmlns="{NS}"><Page imageWidth="100" imageHeight="50"><TextRegion><Coords points="0,0 100,0 100,50 0,50"/><TextLine><Coords points="2,3 80,3 80,32 2,32"/><TextEquiv conf="0.91"><Unicode>안녕하세요 &amp; 반갑습니다</Unicode></TextEquiv></TextLine><TextEquiv conf="0.91"><Unicode>중복</Unicode></TextEquiv></TextRegion></Page></PcGts>"#)}
    #[test] fn exact_korean_line_not_region_and_xml_entities(){
        assert_eq!(lines(xml().as_bytes(),100,50).unwrap(),vec![([2,3,80,32],"안녕하세요 & 반갑습니다".into())]);
    }
    #[test] fn rejects_truncated_oversized_dtd_wrong_dimensions_bad_bounds(){
      for bad in [xml().replace("</Page>",""),xml().replace("2,3 80,3","-2,3 80,3"),xml().replace("imageWidth=\"100\"","imageWidth=\"99\""),format!("<!DOCTYPE PcGts>{}",xml()),"x".repeat(512*1024+1),xml().replace("0.91","NaN")] {assert!(lines(bad.as_bytes(),100,50).is_err());}
    }
    #[test] fn rejects_wrong_namespace_nested_text_and_duplicate_page(){
      for bad in [xml().replace(NS,"urn:wrong"),xml().replace("안녕하세요","<untrusted>text</untrusted>"),xml().replace("</Page>","</Page><Page/>")] {assert!(lines(bad.as_bytes(),100,50).is_err());}
    }
    #[test] fn skip_low_confidence(){
      assert!(lines(xml().replace("0.91","0.10").as_bytes(),100,50).unwrap().is_empty());
    }
}
