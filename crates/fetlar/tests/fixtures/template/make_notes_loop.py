from mk_docx import *
R=lambda t: '<w:r><w:t xml:space="preserve">%s</w:t></w:r>'%t
fn='<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes '+W+'><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r>'+R(' Note for {{.}} ({{fnv}})')+'</w:p></w:footnote></w:footnotes>'
rels='<Relationship Id="rIdF" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>'
ct='<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>'
body=P('{{#items}}')+'<w:p>'+R('item {{.}}')+'<w:r><w:footnoteReference w:id="1"/></w:r></w:p>'+P('{{/items}}')
docx('w3c.docx', body, {'word/footnotes.xml':fn}, rels, ct)
