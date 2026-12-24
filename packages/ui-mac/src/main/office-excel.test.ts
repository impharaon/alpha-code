// Integration: actual -I Office Python, app modules and OOXML. LO journeys are one-time acceptance.
import { beforeAll, describe, expect, test } from "bun:test"
import { join } from "node:path"
import { statSync } from "node:fs"
import { spawnSync } from "node:child_process"
import { buildOfficeRuntime, installOfficeExcel } from "../../../ext/scripts/build-office-runtime"
import { officePythonPath } from "../../../ext/host/shared/document-resources"
// Build (or reuse) the runtime like office-mcp.test.ts: a fresh clone has no native/office-runtime, and
// installOfficeExcel only syncs the Excel module into a runtime that must already exist.
let runtime: string
beforeAll(async () => {
  runtime = (await buildOfficeRuntime({ arch: process.arch === "x64" ? "x64" : "arm64" })).dir
}, 900_000)
function run(body: string) {
  const result = spawnSync(officePythonPath(runtime, process.platform), ["-I", "-B", "-c", `
import json,tempfile,zipfile
from pathlib import Path
from openpyxl import Workbook,load_workbook
from codepuppy_office import OfficeExcel
with tempfile.TemporaryDirectory() as directory:
 path=Path(directory)/'sample.xlsx'
 workbook=Workbook();workbook.active.title='Data'
 workbook.active.append(['Region','Amount']);workbook.active.append(['East',12]);workbook.active.append(['West',4])
 workbook.create_sheet('Summary');workbook.save(path)
${body.split("\n").map((line) => " " + line).join("\n")}
`], { encoding: "utf8" })
  expect(result.status, result.stderr).toBe(0)
}
describe("OfficeExcel", () => {
  test("isolated reads calculate values, mark unsupported formulas missing and locate reference errors", () => run(`
with OfficeExcel.edit(str(path)) as w:
 w['Data']['C2']='=B2*2';w['Data']['D2']='=#REF!';w['Data']['E2']='=UNSUPPORTED(B2)'
value=OfficeExcel.inspect(json.dumps({'action':'range','path':str(path),'sheet':'Data','mode':'both'}))
cells={c['address']:c for c in value['cells']}
assert cells['C2']['value']==24 and cells['C2']['valueSource']=='community-evaluator'
assert cells['E2']['value'] is None and cells['E2']['valueSource']=='missing'
assert value['errors']==[{'sheet':'Data','cell':'D2','formula':'=#REF!','error':'#REF!'}]
assert value['uncalculated'][0]['cell']=='E2'
`))
  test("sort and literal replacement use the shared save path", () => run(`
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B3','sortBy':[{'column':'Amount'}]}))
assert load_workbook(path)['Data']['A2'].value=='West'
with OfficeExcel.edit(str(path)) as w:w['Data']['A2']='a.b'
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'replace','query':'.','replacement':'-'}))
assert load_workbook(path)['Data']['A2'].value=='a-b'
`))
  test("object schemas preserve required upstream types/defaults and reject unknown fields", () => run(`
schema=OfficeExcel.object_schema('create_pivot_table')
assert schema['inputSchema']['required']==['sheet','at','source','row_fields','value_fields']
assert 'maxItems' not in schema['inputSchema']['properties']['row_fields']
assert 'target' in OfficeExcel.object_schema('add_slicer')['inputSchema']['properties']
try:OfficeExcel.objects(str(path),'delete_pivot_table',json.dumps({'sheet':'Summary','name':'x','unknown':1}))
except Exception as e:assert 'unknown' in str(e)
else:raise AssertionError('unknown field accepted')
`))
  test("saving edited pivot sources rebuilds from current formulas and retains slicers/sparklines", () => run(`
with OfficeExcel.edit(str(path)) as w:w['Data']['B2']='=10+2'
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'A1','source':'Data!A1:B3','row_fields':['Region'],'value_fields':[{'field':'Amount'}]}))
OfficeExcel.objects(str(path),'add_slicer',json.dumps({'sheet':'Summary','target':{'sheet':'Summary','name':'PivotTable1'},'field':'Region','at':'E2'}))
OfficeExcel.objects(str(path),'add_sparklines',json.dumps({'sheet':'Data','range':'D2:D3','source':'Data!B2:C3'}))
with OfficeExcel.edit(str(path)) as w:w['Data']['B2']='=20+2'
assert load_workbook(path)['Summary']['B2'].value==22
with zipfile.ZipFile(path) as archive:
 assert any('slicer' in name.lower() for name in archive.namelist())
 assert b'sparkline' in archive.read('xl/worksheets/sheet1.xml')
`))
  test("a non-rebuildable pivot is retained with diagnostics while the source edit is saved", () => run(`
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'A1','source':'Data!A1:B3','row_fields':['Region'],'value_fields':[{'field':'Amount'}]}))
# Controlled can_rebuild=false boundary on a real generated pivot, not an Excel-authored fixture claim.
with OfficeExcel.edit(str(path)) as w:w['Summary']._pivots[0].cache.refreshedBy='Excel'
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'replace','query':'East','replacement':'North'}))
assert result['diagnostics'][0]['kind']=='pivot-not-rebuilt'
assert result['diagnostics'][0]['sheet']=='Summary' and result['diagnostics'][0]['pivot']=='PivotTable1'
assert 'Excel' in result['diagnostics'][0]['detail'] and 'open' in result['diagnostics'][0]['detail']
actual=load_workbook(path)
assert actual['Data']['A2'].value=='North' and len(actual['Summary']._pivots)==1
# Excel recalculates it when the file is opened, as the slicer path already asks.
assert actual['Summary']._pivots[0].cache.refreshOnLoad
`))

  // #1952: rebuilding a sorted source reorders the shared items; slicers keep their values, not positions.
  const quarters = `
from excel_mcp.operations.slicer_manage import list_slicers
book=Workbook();data=book.active;data.title='Data'
for row in [['Quarter','Region','Amount'],['Q1','East',1000],['Q2','East',5000],['Q3','West',2000],['Q4','East',10000],['Q2','West',700]]:data.append(row)
book.create_sheet('Summary');book.save(path)
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'A1','source':'Data!A1:C6','row_fields':['Quarter'],'value_fields':[{'field':'Amount'}]}))
for field,chosen,at in [('Quarter',['Q2','Q4'],'E2'),('Region',['East'],'H2')]:
 OfficeExcel.objects(str(path),'add_slicer',json.dumps({'sheet':'Summary','target':{'sheet':'Summary','name':'PivotTable1'},'field':field,'at':at,'selected_items':chosen}))
def selected():
 with OfficeExcel.edit(str(path)) as w:return {s.field:s.selected_items for s in list_slicers(w,w['Summary'])}
def total():
 summary=load_workbook(path)['Summary']
 return next(summary.cell(row,2).value for row in range(1,20) if summary.cell(row,1).value=='Grand Total')
assert selected()=={'Quarter':['Q2','Q4'],'Region':['East']} and total()==15000
`
  test("sorting a pivot source keeps every slicer of the shared cache on the same values", () => run(`${quarters}
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:C6','sortBy':[{'column':'Amount','order':'descending'}]}))
assert result['diagnostics']==[],result['diagnostics']
assert load_workbook(path)['Data']['A2'].value=='Q4'
assert selected()=={'Quarter':['Q2','Q4'],'Region':['East']},selected()
assert total()==15000
`))
  test("a selected slicer value that leaves the source is dropped with a diagnostic, not moved to another value", () => run(`${quarters}
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'replace','query':'Q4','replacement':'Q5','exact':True}))
assert {'kind':'slicer-item-removed','field':'Quarter','value':'Q4'} in result['diagnostics'],result['diagnostics']
assert not [d for d in result['diagnostics'] if d['kind']=='pivot-not-rebuilt'],result['diagnostics']
assert selected()=={'Quarter':['Q2'],'Region':['East']},selected()
assert total()==5000
`))

  test("a slicer keeps a number item apart from text with the same digits when the source is sorted", () => run(`
from excel_mcp.operations.slicer_manage import list_slicers
book=Workbook();data=book.active;data.title='Data'
for row in [['Code','Amount'],['1',100],[1,10],['2',1]]:data.append(row)
book.create_sheet('Summary');book.save(path)
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'A1','source':'Data!A1:B4','row_fields':['Code'],'value_fields':[{'field':'Amount'}]}))
OfficeExcel.objects(str(path),'add_slicer',json.dumps({'sheet':'Summary','target':{'sheet':'Summary','name':'PivotTable1'},'field':'Code','at':'E2','selected_items':['1']}))
from excel_mcp.operations.pivot_rebuild import field_labels
from excel_mcp.operations.slicer_index import caches
from excel_mcp.operations.slicer_xml import with_pivot_items
def total():
 summary=load_workbook(path)['Summary']
 return next(summary.cell(row,2).value for row in range(1,20) if summary.cell(row,1).value=='Grand Total')
def shown():
 with OfficeExcel.edit(str(path)) as w:
  pivot=w['Summary']._pivots[0];labels=field_labels(pivot.cache.cacheFields[0])
  return [labels[i.x] for i in pivot.pivotFields[0].items if i.t!='default' and not i.h]
number=lambda value:not isinstance(value,str) and value==1
# The PivotTable and its slicer show the number 1, not the text '1' (two items with the same digits).
with OfficeExcel.edit(str(path)) as w:
 pivot=w['Summary']._pivots[0];labels=field_labels(pivot.cache.cacheFields[0])
 for item in pivot.pivotFields[0].items:
  if item.t!='default':item.h=None if number(labels[item.x]) else True
 for link,info in caches(w).values():
  link.target.data=with_pivot_items(link.target.data.decode('utf-8'),[(x,number(labels[x])) for x in range(len(labels))],set()).encode('utf-8')
assert [type(v) for v in shown()]==[float],shown()
# Ascending by Amount reorders the items and makes the PivotTable again: the figures add up the number 1's row only.
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B4','sortBy':[{'column':'Amount'}]}))
assert result['diagnostics']==[],result['diagnostics']
assert [type(v) for v in shown()]==[float],shown()
assert total()==10,total()
`))

  test("when every selected slicer value leaves the source the slicer selects nothing and the pivot shows no figures", () => run(`${quarters}
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'replace','query':'East','replacement':'North','exact':True}))
assert {'kind':'slicer-item-removed','field':'Region','value':'East'} in result['diagnostics'],result['diagnostics']
assert not [d for d in result['diagnostics'] if d['kind']=='pivot-not-rebuilt'],result['diagnostics']
assert selected()=={'Quarter':['Q2','Q4'],'Region':[]},selected()
summary=load_workbook(path)['Summary']
totals=[summary.cell(row,2).value for row in range(1,20) if summary.cell(row,1).value=='Grand Total']
assert totals in ([],[None],[0]),totals
`))

  test("two PivotTables on one cache are made again together, each keeping the items of its own fields", () => run(`
from excel_mcp.operations import slicer_pivot
from excel_mcp.operations.slicer_manage import list_slicers
book=Workbook();data=book.active;data.title='Data'
for row in [['Quarter','Region','Amount'],['Q1','East',1000],['Q2','East',5000],['Q3','West',2000],['Q4','East',10000],['Q2','West',700]]:data.append(row)
book.create_sheet('Summary');book.save(path)
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'A1','source':'Data!A1:C6','row_fields':['Quarter'],'value_fields':[{'field':'Amount'}]}))
OfficeExcel.objects(str(path),'create_pivot_table',json.dumps({'sheet':'Summary','at':'J1','source':'Data!A1:C6','row_fields':['Region'],'value_fields':[{'field':'Amount'}]}))
with OfficeExcel.edit(str(path)) as w:
 first,second=sorted(w['Summary']._pivots,key=lambda p:p.name)
 slicer_pivot.share_caches(w)
 slicer_pivot.ensure_items(first.cache,[f.name for f in first.cache.cacheFields].index('Region'))
 second.cacheId=first.cacheId;second.cache=first.cache
OfficeExcel.objects(str(path),'add_slicer',json.dumps({'sheet':'Summary','target':{'sheet':'Summary','name':'PivotTable2'},'field':'Region','at':'E2','selected_items':['East']}))
def check():
 with zipfile.ZipFile(path) as archive:
  caches=[n for n in archive.namelist() if n.startswith('xl/pivotCache/pivotCacheDefinition')]
  assert len(caches)==1,caches
 summary=load_workbook(path)['Summary']
 grand=lambda column:[summary.cell(row,column+1).value for row in range(1,20) if summary.cell(row,column).value=='Grand Total']
 assert grand(1)==[18700],grand(1)
 assert grand(10)==[16000],grand(10)
 pivots={p.name:p for p in summary._pivots}
 cache=pivots['PivotTable2'].cache
 assert cache.cacheFields[[f.name for f in cache.cacheFields].index('Region')].sharedItems._fields
check()
result=OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:C6','sortBy':[{'column':'Amount','order':'descending'}]}))
assert result['diagnostics']==[],result['diagnostics']
with OfficeExcel.edit(str(path)) as w:assert [s.selected_items for s in list_slicers(w,w['Summary'])]==[['East']]
check()
`))

  test("sorting under a stored color filter re-applies it to the cells' current fills", () => run(`
from openpyxl.styles import PatternFill
from excel_mcp.operations.filters import AutoFilter,apply_auto_filter
book=Workbook();data=book.active;data.title='Data'
for row in [['Region','Amount'],['East',3],['West',1],['East',4],['West',2]]:data.append(row)
yellow=lambda:PatternFill(fill_type='solid',fgColor='FFFFFF00')
data['A2'].fill=yellow();data['A4'].fill=yellow()
book.save(path)
with OfficeExcel.edit(str(path)) as w:apply_auto_filter(w['Data'],AutoFilter(range='A1:B5',filters=[{'column':'Region','type':'color','color':'FFFF00'}]),lambda area:{},None)
assert [load_workbook(path)['Data'].row_dimensions[row].hidden for row in range(2,6)]==[False,True,False,True]
# The fill of the 'West 1' row changes after filtering: its hidden mark is now stale.
with OfficeExcel.edit(str(path)) as w:w['Data']['A3'].fill=yellow()
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B5','sortBy':[{'column':'Amount'}]}))
sheet=load_workbook(path)['Data']
assert [sheet.cell(row,2).value for row in range(2,6)]==[1,2,3,4]
assert [sheet.cell(row,2).value for row in range(2,6) if not sheet.row_dimensions[row].hidden]==[1,3,4]
`))

  test("an empty filter column (a hidden button and no criterion) filters nothing, so the other criteria still apply after a sort", () => run(`
from openpyxl.worksheet.filters import FilterColumn as StoredColumn
from excel_mcp.operations.filters import AutoFilter,apply_auto_filter
book=Workbook();data=book.active;data.title='Data'
for row in [['Region','Amount'],['East',3],['West',1],['East',4],['West',2]]:data.append(row)
book.save(path)
with OfficeExcel.edit(str(path)) as w:apply_auto_filter(w['Data'],AutoFilter(range='A1:B5',filters=[{'column':'Region','type':'values','values':['East']}]),lambda area:{},None)
with OfficeExcel.edit(str(path)) as w:
 w['Data'].auto_filter.filterColumn.append(StoredColumn(colId=1,hiddenButton=True))
 w['Data']['A3']='East'
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B5','sortBy':[{'column':'Amount'}]}))
sheet=load_workbook(path)['Data']
assert [sheet.cell(row,2).value for row in range(2,6)]==[1,2,3,4]
assert [sheet.cell(row,2).value for row in range(2,6) if not sheet.row_dimensions[row].hidden]==[1,3,4]
`))

  test("sorting a filtered range hides the rows that fail the stored criteria, wherever they moved", () => run(`
from excel_mcp.operations.filters import AutoFilter,apply_auto_filter
book=Workbook();data=book.active;data.title='Data'
for row in [['Region','Amount'],['East',3],['West',1],['East',4],['West',2]]:data.append(row)
book.save(path)
with OfficeExcel.edit(str(path)) as w:apply_auto_filter(w['Data'],AutoFilter(range='A1:B5',filters=[{'column':'Region','type':'values','values':['East']}]),lambda area:{},None)
assert [load_workbook(path)['Data'].row_dimensions[row].hidden for row in range(2,6)]==[False,True,False,True]
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B5','sortBy':[{'column':'Amount'}]}))
sheet=load_workbook(path)['Data']
assert [sheet.cell(row,1).value for row in range(2,6)]==['West','West','East','East']
assert [sheet.row_dimensions[row].hidden for row in range(2,6)]==[True,True,False,False]
assert [sheet.cell(row,2).value for row in range(2,6) if not sheet.row_dimensions[row].hidden]==[3,4]
`))
  test("sorting under a filter this server cannot read moves each row's hidden mark with the row", () => run(`
from openpyxl.worksheet.filters import DynamicFilter,FilterColumn
book=Workbook();data=book.active;data.title='Data'
for row in [['Region','Amount'],['East',4],['West',1],['East',3],['West',2]]:data.append(row)
data.auto_filter.ref='A1:B5';data.auto_filter.filterColumn=[FilterColumn(colId=1,dynamicFilter=DynamicFilter(type='today'))]
for row in (2,4):data.row_dimensions[row].hidden=True
book.save(path)
OfficeExcel.apply_edit(json.dumps({'path':str(path),'action':'sort','sheet':'Data','range':'A1:B5','sortBy':[{'column':'Amount'}]}))
sheet=load_workbook(path)['Data']
assert [sheet.cell(row,2).value for row in range(2,6)]==[1,2,3,4]
assert [sheet.cell(row,2).value for row in range(2,6) if sheet.row_dimensions[row].hidden]==[3,4]
`))

  test("source changes are not overwritten and read cursors bind their workbook version", () => run(`
try:
 with OfficeExcel.edit(str(path)) as w:
  w['Data']['B2']=90
  other=load_workbook(path);other['Data']['B2']=88;other.save(path)
except Exception as error:assert 'source-changed' in str(error)
else:raise AssertionError('concurrent edit overwritten')
assert load_workbook(path)['Data']['B2'].value==88
first=OfficeExcel.inspect(json.dumps({'action':'range','path':str(path),'sheet':'Data','rows':1}))
assert first['nextCursor']
with OfficeExcel.edit(str(path)) as w:w['Data']['B2']=77
try:OfficeExcel.inspect(json.dumps({'action':'range','path':str(path),'sheet':'Data','cursor':first['nextCursor']}))
except Exception as error:assert 'source-changed' in str(error)
else:raise AssertionError('old cursor accepted')
`))
  test("Python consumes live projection changes, rejects regression and in-flight pin/configuration changes", () => run(`
import os
from codepuppy_office.recalculate import read_projection
host=Path(directory)/'host.json'
value={'schemaVersion':1,'sequence':0,'sidecarGeneration':8,'registrationId':'registration','location':{'directory':directory},'status':'active','pinId':'libreoffice/darwin-arm64/test','pinSha256':'a'*64,'runtime':{'phase':'preparing','stage':'download'},'jobs':{'root':directory,'profileSeed':directory,'fontconfigTemplate':None,'configurationSha256':'b'*64,'timeoutMs':180000}}
host.write_text(json.dumps(value));os.environ['CODEPUPPY_DOCUMENT_HOST']=str(host)
assert OfficeExcel.recalculate(str(path))['status']=='pending'
value['runtime']={'phase':'ready','executable':__import__('sys').executable,'version':'test'};host.write_text(json.dumps(value))
_,binding=read_projection()
value['sequence']=1;value['pinSha256']='c'*64;host.write_text(json.dumps(value))
try:read_projection(binding)
except RuntimeError as error:assert 'pin/configuration' in str(error)
else:raise AssertionError('in-flight pin change accepted')
value['sequence']=0;host.write_text(json.dumps(value))
assert OfficeExcel.recalculate(str(path))['code']=='runtime'
value={key:value[key] for key in ['schemaVersion','sequence','sidecarGeneration','registrationId','location']}
value.update(sequence=2,status='invalidated',reason='location-disposed');host.write_text(json.dumps(value))
assert OfficeExcel.recalculate(str(path))['code']=='runtime'
host.write_text('{')
assert OfficeExcel.recalculate(str(path))['code']=='runtime'
`))

  test("real LibreOffice caches merge into the original package without changing formulas or extension parts", () => run(`
import hashlib
from codepuppy_office.cache import merge_caches
original=Path(${JSON.stringify(join(import.meta.dir, "../../../ext/test-fixtures/office-excel/cache-original.xlsx"))})
calculated=Path(${JSON.stringify(join(import.meta.dir, "../../../ext/test-fixtures/office-excel/cache-calculated.xlsx"))})
content,count,errors=merge_caches(original,calculated)
path.write_bytes(content)
actual=load_workbook(path,data_only=True)
assert count==4 and actual['Summary']['H2'].value==20100
assert actual['Summary']['I2'].value=='中文' and actual['Summary']['J2'].value is True
# The fixture records pinned LibreOffice's computed value for an imported =#REF! literal.
assert errors==[{'sheet':'Summary','cell':'K2','formula':'=#REF!','error':'#NAME?'}]
assert load_workbook(path)['Summary']['K2'].value=='=#REF!'
with zipfile.ZipFile(original) as before,zipfile.ZipFile(path) as after:
 for name in before.namelist():
  if name.startswith('xl/worksheets/sheet') or name.startswith('xl/charts/chart'):continue
  assert before.read(name)==after.read(name),name
 assert b'20100' in after.read('xl/charts/chart1.xml')
`))

  test("missing runtime projection fails recalculation without preventing normal edits", () => run(`
import os
os.environ.pop('CODEPUPPY_DOCUMENT_HOST',None)
assert OfficeExcel.recalculate(str(path))['code']=='runtime'
with OfficeExcel.edit(str(path)) as w:w['Data']['B2']=55
assert load_workbook(path)['Data']['B2'].value==55
`))
})

for (const [name, source, calculated] of [
  ["decimal", "=0.10+A1", "=0.1+A1"],
  ["function case", "=sum(A1)", "=SUM(A1)"],
  ["reference case and sheet quotes", "='Sales'!$a$1", "=Sales!$A$1"],
] as const) test(`formula tokens normalize ${name} as observed in the pinned LO save`, () => run(`
from codepuppy_office.cache import expression
assert expression(${JSON.stringify(source)}) == expression(${JSON.stringify(calculated)})
assert expression('="MiXeD"') != expression('="mixed"')
assert expression('=A1+1') != expression('=A1+2')
`))


test("vendoring refuses a missing adaptation anchor instead of silently dropping the save guard", () => run(`
import runpy
module=runpy.run_path(${JSON.stringify(join(import.meta.dir, "../../../ext/scripts/vendor-office-excel.py"))})
replace=module['replace_source']
source='temp_path.replace(path)'
assert replace(source,source,'guarded_save()')=='guarded_save()'
try:replace(source,'missing anchor','unguarded_save()')
except AssertionError as error:assert 'adaptation anchor' in str(error)
else:raise AssertionError('missing source adaptation was silently ignored')
`))

for (const mode of ["permissions", "termination"] as const) test(`cache replacement preserves source permissions and cleans its temporary file on ${mode}`, () => run(`
import os,subprocess,sys,textwrap
from shutil import copyfile
original=Path(${JSON.stringify(join(import.meta.dir, "../../../ext/test-fixtures/office-excel/cache-original.xlsx"))})
calculated=Path(${JSON.stringify(join(import.meta.dir, "../../../ext/test-fixtures/office-excel/cache-calculated.xlsx"))})
copyfile(original,path);path.chmod(0o640)
# The LO execution boundary is controlled; the package and calculated caches are the real LO fixtures.
code="""
import importlib,os,signal,sys
from pathlib import Path
from shutil import copyfile
module=importlib.import_module('codepuppy_office.recalculate')
path=Path(sys.argv[1]);root=path.parent
seed=root/'seed';(seed/'user/basic/Standard').mkdir(parents=True)
(seed/'user/basic/Standard/Module1.xba').write_text('controlled execution boundary')
projection={'runtime':{'phase':'ready','executable':'unused'},'jobs':{'root':str(root),'profileSeed':str(seed),'fontconfigTemplate':None,'timeoutMs':180000}}
module.read_projection=lambda expected=None:(projection,())
module.sys.platform='win32' # No fontconfig is needed by this controlled executor.
module.run=lambda command,*args:copyfile(sys.argv[2],command[-1]) if command[-1]!='--terminate_after_init' else None
if sys.argv[3]=='termination':
 def interrupt(source,destination):os.kill(os.getpid(),signal.SIGTERM)
 module.os.replace=interrupt
result=module.recalculate(str(path))
assert result['status']=='recalculated',result
"""
result=subprocess.run([sys.executable,'-I','-B','-c',textwrap.dedent(code),str(path),str(calculated),${JSON.stringify(mode)}],capture_output=True,text=True)
assert not list(path.parent.glob('.~recalculate-*.tmp')),'cache temporary file survived termination'
if ${JSON.stringify(mode)}=='permissions':
 assert result.returncode==0,result.stderr
 assert path.stat().st_mode & 0o777==0o640,oct(path.stat().st_mode)
else:
 assert result.returncode!=0
 assert path.read_bytes()==original.read_bytes(),'termination replaced the source'
`))


test("reinstalling the same pinned Excel snapshot preserves reader-visible modules", () => {
  const python = officePythonPath(runtime, process.platform)
  const result = spawnSync(python, ["-I", "-B", "-c", "import sysconfig;print(sysconfig.get_path('purelib'))"], { encoding: "utf8" })
  expect(result.status, result.stderr).toBe(0)
  const module = join(result.stdout.trim(), "excel_mcp", "text_budget.py")
  const before = statSync(module).ino
  installOfficeExcel(runtime)
  expect(statSync(module).ino).toBe(before)
})
