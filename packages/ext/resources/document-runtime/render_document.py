"""Fixed Office/PDF renderer. Receives a Location-owned job descriptor, never code."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile
import xml.etree.ElementTree as ET
import pypdfium2

RELATIONSHIPS = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships'
PACKAGE_RELATIONSHIPS = '{http://schemas.openxmlformats.org/package/2006/relationships}'
W = '{http://schemas.openxmlformats.org/wordprocessingml/2006/main}'
A = '{http://schemas.openxmlformats.org/drawingml/2006/main}'
P = '{http://schemas.openxmlformats.org/presentationml/2006/main}'
THEME_SLOTS = ('dk1', 'lt1', 'dk2', 'lt2', 'accent1', 'accent2', 'accent3', 'accent4', 'accent5', 'accent6', 'hlink', 'folHlink')


class RenderFailure(Exception):
    def __init__(self, code, detail):
        self.code = code
        super().__init__(detail)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


class Mismatch(Exception):
    """The first part of a candidate template the finished file does not carry unchanged."""


# Uncompressed bytes the template check may read from one package (design §4.2 r6; code review R1-4). Templates and
# ordinary deliverables are far below it; past it the receipt only cannot attribute the source. Generation is not limited.
COMPARE_BOUND = 16 * 1024 * 1024


class Uncompared(Exception):
    """A package whose compared parts expand past COMPARE_BOUND."""


class Package:
    """Bounded, cached reads of only the parts the template check compares; nothing else in the ZIP is decompressed."""

    def __init__(self, archive, label):
        self.archive, self.label, self.left, self.parts, self.digests, self.forms = archive, label, COMPARE_BOUND, {}, {}, {}
        self.names = set(archive.namelist())

    def namelist(self):
        return self.names

    def charge(self, size):
        self.left -= size
        if self.left < 0:
            raise Uncompared(self.label + ' expands past ' + str(COMPARE_BOUND // 1048576) + ' MiB in the parts compared')

    def read(self, name):
        if name not in self.parts:
            with self.archive.open(name) as stream:
                data = stream.read(max(self.left, 0) + 1)
            self.charge(len(data))
            self.parts[name] = data
        return self.parts[name]

    def digest(self, name):
        if name not in self.digests:
            value = hashlib.sha256()
            with self.archive.open(name) as stream:
                for chunk in iter(lambda: stream.read(1 << 20), b''):
                    self.charge(len(chunk))
                    value.update(chunk)
            self.digests[name] = value.hexdigest()
        return self.digests[name]


def canonical(element):
    tail, element.tail = element.tail, None
    try:
        return ET.canonicalize(ET.tostring(element, encoding='unicode'), strip_text=True, rewrite_prefixes=True)
    finally:
        element.tail = tail


def custom_properties(archive):
    if 'docProps/custom.xml' not in archive.namelist():
        return {}
    return {prop.get('name'): prop[0].text for prop in ET.fromstring(archive.read('docProps/custom.xml')) if len(prop)}


def relationships(archive, part):
    """Id -> (part name or external target, external, relationship type) for one package part."""
    folder, name = part.rpartition('/')[0], part.rpartition('/')[2]
    rels = (folder + '/' if folder else '') + '_rels/' + name + '.rels'
    if rels not in archive.namelist():
        return {}
    result = {}
    for rel in ET.fromstring(archive.read(rels)).iter(PACKAGE_RELATIONSHIPS + 'Relationship'):
        target = rel.get('Target', '')
        if rel.get('TargetMode') == 'External':
            result[rel.get('Id')] = (target, True, rel.get('Type', ''))
            continue
        parts = ([] if target.startswith('/') else folder.split('/') if folder else [])
        for segment in target.lstrip('/').split('/'):
            if segment == '..':
                parts = parts[:-1]
            elif segment not in ('', '.'):
                parts.append(segment)
        result[rel.get('Id')] = ('/'.join(parts), False, rel.get('Type', ''))
    return result


def related(archive, part, kind):
    return [target for target, external, rel_type in relationships(archive, part).values() if not external and rel_type.endswith('/' + kind)]


def pptx_structure(archive):
    """What a presentation lacks that PowerPoint and Keynote need to open it, or None (#1962).

    Every slide, slide master, slide layout and theme a relationship names must be a part of the package; a relationship
    to an external target names no part."""
    names = set(archive.namelist())
    presentation = 'ppt/presentation.xml'
    targets = relationships(archive, presentation)
    slides = []
    for slide in ET.fromstring(archive.read(presentation)).iter(P + 'sldId'):
        rid = slide.get('{' + RELATIONSHIPS + '}id')
        target, external, rel_type = targets.get(rid, ('', True, ''))
        if external or target not in names:
            return 'slide ' + str(rid) + ' (' + (target or 'no relationship') + ') is not in the package'
        # The OPC relationship type is what makes the part a slide; a slide id that names a master or any other part
        # opens in no presentation program.
        if not rel_type.endswith('/slide'):
            return 'slide ' + str(rid) + ' (' + target + ') is not a slide relationship'
        slides.append(target)
    masters = related(archive, presentation, 'slideMaster')
    if not masters:
        return 'the presentation has no slide master'
    layouts = []
    for slide in slides:
        found = related(archive, slide, 'slideLayout')
        if not found:
            return slide + ' has no slide layout'
        layouts += [(layout, slide) for layout in found]
    for master in masters:
        if master not in names:
            return 'slide master ' + master + ' is not in the package'
        layouts += [(layout, master) for layout in related(archive, master, 'slideLayout')]
    for layout, owner in layouts:
        if layout not in names:
            return 'slide layout ' + layout + ' of ' + owner + ' is not in the package'
        found = related(archive, layout, 'slideMaster')
        if not found:
            return layout + ' has no slide master'
        for master in found:
            if master not in names:
                return 'slide master ' + master + ' of ' + layout + ' is not in the package'
            if master not in masters:
                masters.append(master)
    for master in masters:
        themes = related(archive, master, 'theme')
        if not themes:
            return master + ' has no theme'
        for theme in themes:
            if theme not in names:
                return 'theme ' + theme + ' of ' + master + ' is not in the package'
    return None


def theme_color(theme, slot):
    node = theme.find(A + 'themeElements/' + A + 'clrScheme/' + A + slot)
    for child in node if node is not None else []:
        value = child.get('val') if child.tag == A + 'srgbClr' else child.get('lastClr') if child.tag == A + 'sysClr' else None
        if value:
            return value.upper()
    return None


def theme_fonts(theme, group):
    node = theme.find(A + 'themeElements/' + A + 'fontScheme/' + A + group)
    if node is None:
        return {}, {}
    faces = {tag: (node.find(A + tag).get('typeface', '') if node.find(A + tag) is not None else '') for tag in ('latin', 'ea', 'cs')}
    return faces, {font.get('script'): font.get('typeface', '') for font in node.iter(A + 'font')}


def same_theme_dependencies(template_theme, artifact_theme):
    """WordprocessingML styles reach the theme only through its colors and fonts (fmtScheme is not compared)."""
    for slot in THEME_SLOTS:
        if theme_color(template_theme, slot) != theme_color(artifact_theme, slot):
            raise Mismatch('theme color ' + slot + ' differs')
    for group in ('majorFont', 'minorFont'):
        template_faces, template_scripts = theme_fonts(template_theme, group)
        artifact_faces, artifact_scripts = theme_fonts(artifact_theme, group)
        for tag, face in template_faces.items():
            if artifact_faces.get(tag) != face:
                raise Mismatch('theme ' + group + ' ' + tag + ' font differs')
        for script, face in template_scripts.items():
            if artifact_scripts.get(script) != face:
                raise Mismatch('theme ' + group + ' ' + script + ' font differs')


MARGINS = ('top', 'right', 'bottom', 'left', 'header', 'footer')


def twips(node, names):
    values = tuple(node.get(W + name) if node is not None else None for name in names)
    return tuple(int(value) if value is not None and value.lstrip('-').isdigit() else value for value in values)


def docx_identity(template, artifact):
    template_styles = ET.fromstring(template.read('word/styles.xml'))
    artifact_styles = ET.fromstring(artifact.read('word/styles.xml'))
    styles = {style.get(W + 'styleId'): style for style in artifact_styles.iter(W + 'style')}
    numbered = set()
    for style in template_styles.iter(W + 'style'):
        style_id = style.get(W + 'styleId')
        if style_id not in styles:
            raise Mismatch('style ' + str(style_id) + ' is missing')
        if canonical(style) != canonical(styles[style_id]):
            raise Mismatch('style ' + str(style_id) + ' differs')
        if style.find(W + 'pPr/' + W + 'numPr/' + W + 'numId') is not None:
            numbered.add(style_id)
    template_defaults, artifact_defaults = (root.find(W + 'docDefaults') for root in (template_styles, artifact_styles))
    if (template_defaults is None) != (artifact_defaults is None) or (template_defaults is not None and canonical(template_defaults) != canonical(artifact_defaults)):
        raise Mismatch('docDefaults differ')
    themes = [related(archive, 'word/document.xml', 'theme') for archive in (template, artifact)]
    if not themes[0] or not themes[1]:
        raise Mismatch('theme part is missing')
    same_theme_dependencies(ET.fromstring(template.read(themes[0][0])), ET.fromstring(artifact.read(themes[1][0])))
    first = next(ET.fromstring(template.read('word/document.xml')).iter(W + 'sectPr'), None)
    if first is None or first.find(W + 'pgSz') is None or first.find(W + 'pgMar') is None:
        raise Mismatch('template first section has no page size or margins')
    size = twips(first.find(W + 'pgSz'), ('w', 'h'))
    margins = twips(first.find(W + 'pgMar'), MARGINS)
    document = ET.fromstring(artifact.read('word/document.xml'))
    sections = list(document.iter(W + 'sectPr'))
    if not sections:
        raise Mismatch('the document has no section page settings to compare')
    for section in sections:
        if twips(section.find(W + 'pgMar'), MARGINS) != margins:
            raise Mismatch('page margins differ')
        if twips(section.find(W + 'pgSz'), ('w', 'h')) not in (size, size[::-1]):
            raise Mismatch('page size differs')
    for paragraph in document.iter(W + 'p'):
        style = paragraph.find(W + 'pPr/' + W + 'pStyle')
        if style is not None and style.get(W + 'val') in numbered:
            raise Mismatch('a paragraph uses the numbered template style ' + style.get(W + 'val'))


def relationship_identity(archive, part, drop_layout_list):
    """A master/layout in canonical form, relationship attributes replaced by their targets' identity (design §4.2 r6)."""
    if (part, drop_layout_list) not in archive.forms:
        archive.forms[part, drop_layout_list] = relationship_form(archive, part, drop_layout_list)
    return archive.forms[part, drop_layout_list]


def relationship_form(archive, part, drop_layout_list):
    root = ET.fromstring(archive.read(part))
    if drop_layout_list:
        for node in root.findall(P + 'sldLayoutIdLst'):
            root.remove(node)
    rels = relationships(archive, part)
    for node in root.iter():
        for key, value in list(node.attrib.items()):
            if not key.startswith('{' + RELATIONSHIPS + '}'):
                continue
            target, external, _ = rels.get(value, ('', False, ''))
            node.set(key, 'external:' + target if external else archive.digest(target) if target in archive.namelist() else 'missing:' + value)
    return canonical(root)


def placeholders(archive, part):
    return {(node.get('type', 'obj'), node.get('idx', '0')) for node in ET.fromstring(archive.read(part)).iter(P + 'ph')}


def pptx_identity(template, artifact):
    def masters(archive):
        result = []
        for name in related(archive, 'ppt/presentation.xml', 'slideMaster'):
            themes = related(archive, name, 'theme')
            result.append((name, relationship_identity(archive, name, True), canonical(ET.fromstring(archive.read(themes[0]))) if themes else None))
        return result
    template_masters = masters(template)
    matched = {}
    for name, form, theme in masters(artifact):
        candidate = next((entry for entry in template_masters if entry[1] == form and entry[2] == theme), None)
        if candidate is None:
            raise Mismatch(('the theme of slide master ' if any(entry[1] == form for entry in template_masters) else 'slide master ') + name + ' differs')
        matched[name] = candidate[0]
    for slide in related(artifact, 'ppt/presentation.xml', 'slide'):
        layout = (related(artifact, slide, 'slideLayout') or [None])[0]
        master = (related(artifact, layout, 'slideMaster') or [None])[0] if layout else None
        if master not in matched:
            raise Mismatch(slide + ' is not on a layout of a matched slide master')
        if relationship_identity(artifact, layout, False) not in {relationship_identity(template, name, False) for name in related(template, matched[master], 'slideLayout')}:
            raise Mismatch('the layout of ' + slide + ' differs')
        missing = placeholders(artifact, slide) - placeholders(artifact, layout)
        if missing:
            kind, idx = sorted(missing)[0]
            raise Mismatch('placeholder type=' + kind + ' idx=' + idx + ' on ' + slide + ' is not on its layout')


def template_of(root, kind, snapshot, candidates, diagnostics):
    """The first candidate the finished file carries unchanged (§4.2 r6); every failure is only a diagnostic."""
    with zipfile.ZipFile(snapshot) as archive:
        artifact = Package(archive, 'the file being rendered')
        try:
            claimed = custom_properties(artifact).get('CodePuppyTemplateSource')
        except Exception as error:
            claimed = None
            diagnostics.append('the file properties could not be read for the template check: ' + type(error).__name__ + ': ' + str(error))
        chosen = None
        for index, candidate in enumerate(candidates):
            chosen = compare_candidate(root, kind, index, candidate, artifact, claimed, diagnostics)
            if chosen is not None:
                break
    if kind != 'xlsx' and claimed and (chosen is None or chosen.get('id') != claimed):
        diagnostics.append('the file property CodePuppyTemplateSource says ' + claimed + ', which the style check did not confirm')
    elif chosen is not None and 'id' in chosen and claimed != chosen['id']:
        diagnostics.append('the file matches ' + str(chosen['id']) + ' but its CodePuppyTemplateSource property is ' + (claimed or 'missing'))
    return chosen


def compare_candidate(root, kind, index, candidate, artifact, claimed, diagnostics):
    """One candidate against the finished file, through bounded reads; any failure is a diagnostic and no match."""
    label = 'template candidate ' + str(index + 1) + ' (' + candidate['source'] + ', ' + Path(candidate['path']).name + ')'
    try:
        copy = root / ('template-' + str(index) + '.' + kind)
        shutil.copyfile(candidate['path'], copy)
        if digest(copy) != candidate['sha256']:
            raise Mismatch('it changed before the check')
        with zipfile.ZipFile(copy) as archive:
            template = Package(archive, 'the template')
            own = custom_properties(template)
            if kind == 'xlsx':
                # Excel keeps the property judgement (design §4.2 r6 decision two).
                if claimed != 'bundled:' + Path(candidate['path']).stem:
                    raise Mismatch('CodePuppyTemplateSource is not bundled:' + Path(candidate['path']).stem)
            else:
                (docx_identity if kind == 'docx' else pptx_identity)(template, artifact)
        return {'index': index, **({'id': own.get('CodePuppyTemplateSource'), 'version': own.get('CodePuppyTemplateVersion')} if candidate['source'] == 'bundled' else {})}
    except Mismatch as error:
        diagnostics.append(label + ' not matched: ' + str(error))
    except Uncompared as error:
        diagnostics.append(label + ' not compared: ' + str(error))
    except Exception as error:
        diagnostics.append(label + ' could not be checked: ' + type(error).__name__ + ': ' + str(error))
    return None


def render(job):
    root = Path(job).resolve(strict=True)
    config = json.loads((root / 'render.json').read_text(encoding='utf-8'))
    source = Path(config['source']).resolve(strict=True)
    kind = config['kind']
    if digest(source) != config['sourceSha256']:
        raise RenderFailure('source-changed', 'source changed before snapshot')
    snapshot = root / ('source.' + kind)
    shutil.copyfile(source, snapshot)
    template = None
    diagnostics = []
    if kind in ('docx', 'xlsx', 'pptx'):
        part = {'docx': 'word/document.xml', 'xlsx': 'xl/workbook.xml', 'pptx': 'ppt/presentation.xml'}[kind]
        with zipfile.ZipFile(snapshot) as archive:
            if part not in archive.namelist() or '[Content_Types].xml' not in archive.namelist():
                raise RenderFailure('invalid-input', 'requested kind does not match the Office container')
            if kind == 'pptx':
                try:
                    missing = pptx_structure(archive)
                except ET.ParseError as error:
                    raise RenderFailure('structure', 'malformed presentation XML: ' + str(error)) from error
                if missing:
                    raise RenderFailure('structure', missing)
            if kind == 'docx':
                document_xml = ET.fromstring(archive.read(part))
                w = W
                if any('TOC' in field.get(w + 'instr', '') and not any(node.text for node in field.iter(w + 't')) for field in document_xml.iter(w + 'fldSimple')):
                    diagnostics.append('source Word TOC cache is empty; renderer updates only its snapshot')
                fields = []
                for node in document_xml.iter():
                    if node.tag == w + 'fldChar':
                        field_type = node.get(w + 'fldCharType')
                        if field_type == 'begin':
                            fields.append({'instruction': '', 'text': '', 'result': False})
                        elif fields and field_type == 'separate':
                            fields[-1]['result'] = True
                        elif fields and field_type == 'end':
                            field = fields.pop()
                            if 'PAGEREF' in field['instruction'] and not field['text'].strip():
                                diagnostics.append('source Word PAGEREF cache is empty; renderer updates only its snapshot')
                    elif fields and node.tag == w + 'instrText':
                        fields[-1]['instruction'] += node.text or ''
                    elif fields and fields[-1]['result'] and node.tag == w + 't':
                        fields[-1]['text'] += node.text or ''
        # #1964 design §4.12: a preview conversion only needs the PDF. No template comparison, no page rasters.
        preview = config.get('purpose') == 'preview'
        template = None if preview else template_of(root, kind, snapshot, config.get('templates', []), diagnostics)
        output = root / 'pdf'
        output.mkdir()
        profile = Path(config['profileRoot']).resolve(strict=True)
        environment = os.environ.copy()
        if sys.platform == 'darwin':
            fontconfig = (profile / 'fonts.conf').resolve(strict=True)
            environment['FONTCONFIG_FILE'] = str(fontconfig)
        user_profile = (profile / 'profile').resolve(strict=True)
        filter_name = {'docx': 'writer_pdf_Export', 'xlsx': 'calc_pdf_Export', 'pptx': 'impress_pdf_Export'}[kind]
        command = [config['executable'], '-env:UserInstallation=' + user_profile.as_uri(), '--headless', '--nologo', '--nodefault', '--norestore', '--nofirststartwizard']
        if kind == 'docx':
            initialized = subprocess.run(command + ['--terminate_after_init'], env=environment, capture_output=True, text=True, encoding='utf-8', errors='replace')
            if initialized.returncode:
                raise RenderFailure('conversion', initialized.stderr)
            # LibreOffice itself creates the native Standard/Module1 catalogue. Only our fixed module replaces it.
            module = user_profile / 'user/basic/Standard/Module1.xba'
            if not module.is_file():
                raise RenderFailure('conversion', 'LibreOffice did not create its private Basic catalogue')
            shutil.copyfile(Path(__file__).parent / 'update_fields.xba', module)
            updated = subprocess.run(command + ['vnd.sun.star.script:Standard.Module1.UpdateFieldsAndSave?language=Basic&location=application', str(snapshot)], env=environment, capture_output=True, text=True, encoding='utf-8', errors='replace')
            if updated.returncode:
                raise RenderFailure('conversion', 'Writer field update failed: ' + updated.stderr)
        command += ['--convert-to', 'pdf:' + filter_name, '--outdir', str(output), str(snapshot)]
        result = subprocess.run(command, env=environment, capture_output=True, text=True, encoding='utf-8', errors='replace')
        if result.stderr:
            sys.stderr.write(result.stderr)
        if result.returncode:
            raise RenderFailure('conversion', 'LibreOffice exit ' + str(result.returncode) + ': ' + result.stderr)
        pdf = output / ('source.pdf')
        if not pdf.is_file() or not pdf.stat().st_size:
            raise RenderFailure('conversion', 'LibreOffice did not create a fresh nonempty PDF')
        if preview:
            if digest(source) != config['sourceSha256']:
                raise RenderFailure('source-changed', 'source changed during conversion; original file retained')
            return {'status': 'converted', 'pdfPath': str(pdf), 'pdfSha256': digest(pdf)}
    elif kind == 'pdf':
        pdf = snapshot
    else:
        raise RenderFailure('invalid-input', 'fixed renderer only accepts Office/PDF')
    pages_root = root / 'pages'
    pages_root.mkdir()
    pages = []
    try:
        with pypdfium2.PdfDocument(str(pdf)) as document:
            if len(document) == 0:
                raise RenderFailure('raster', 'PDF has no pages')
            for number in range(len(document)):
                page = document[number]
                try:
                    bitmap = page.render(scale=config.get('dpi', 144) / 72)
                    try:
                        path = pages_root / (str(number + 1) + '.png')
                        image = bitmap.to_pil()
                        try:
                            image.save(path, format='PNG')
                        finally:
                            image.close()
                        pages.append({'number': number + 1, 'path': str(path), 'sha256': digest(path), 'width': bitmap.width, 'height': bitmap.height})
                    finally:
                        bitmap.close()
                finally:
                    page.close()
    except RenderFailure:
        raise
    except Exception as error:
        raise RenderFailure('raster', str(error)) from error
    if digest(source) != config['sourceSha256']:
        raise RenderFailure('source-changed', 'source changed during rendering; original file retained')
    return {'status': 'rendered', 'renderer': 'pdfium' if kind == 'pdf' else 'libreoffice-pdfium', 'rendererVersion': (config.get('version', '') + '; ' if kind != 'pdf' else '') + 'PDFium ' + str(pypdfium2.PDFIUM_INFO) + '; pypdfium2 ' + str(pypdfium2.PYPDFIUM_INFO), 'pages': pages, 'pageCount': len(pages), 'template': template, 'diagnostics': diagnostics}


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    sys.stderr.reconfigure(encoding='utf-8')
    try:
        if len(sys.argv) != 2:
            raise RenderFailure('invalid-input', 'expected fixed job root')
        print(json.dumps(render(sys.argv[1]), ensure_ascii=False))
    except Exception as error:
        code = error.code if isinstance(error, RenderFailure) else 'disk' if isinstance(error, OSError) else 'conversion'
        print(json.dumps({'status': 'failed', 'code': code, 'detail': str(error)}, ensure_ascii=False))
