"""Compare the original address choices with real macOS keyboard, pointer and relaunch behavior."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
from threading import Thread

from PIL import Image, ImageStat
from browser_annotations import browser, fixture, page
from browser_shortcuts import KeyboardSite, press, server
from paste_resources import send
from resources import ROOT
from review_line_reference import current
from review_multifile_resources import set_window
from review_resources import wait_for
from right_panel_preferences import settings as open_panel_settings
from rpc_turn import fixture_env
from shell_widths import Shell
from terminal_height import point
from terminal_pointer import Native
from theme_studio import opened
from worker_settings_window import close_window


def visits(base):
    names = ["潮位记录", "海草样方", "风向图", "样本清单", "水质记录", "物种手册"]
    return [dict(url=base+f"/notes?record={i}",title=f"Shore · {names[i]}" if i<len(names) else f"Field record {i}",
                 visits=8-i if i<len(names) else 1,lastAt=1800000000000-i)
            for i in range(400)]


def bookmarks(base):
    return [dict(id='map',url=base+'/survey?map',title='Shore · 海岸样地图',folder='调查',createdAt=1),
            dict(id='log',url=base+'/notes?log',title='观察日志',folder='调查',createdAt=2)]


def measure_choice(native,send_input,reference,log,site,started):
    def observe(check, label):
        until=time.monotonic()+5
        while time.monotonic()<until:
            result=check()
            if result: return result
            time.sleep(.01)
        raise RuntimeError(label)
    def options(offset,query,index):
        with log.open('rb') as source:
            source.seek(offset)
            for line in source.read().split(b"\n")[:-1]:
                if line.startswith(b'PI_ADDRESS_OPTIONS '):
                    value=json.loads(line[len(b'PI_ADDRESS_OPTIONS '):])
                    if value['query']==query and value['highlight']==index: return value
    base=f'http://127.0.0.1:{site.server_port}'
    expected=[bookmarks(base)[0]['title']]+[v['title'] for v in visits(base)[:6]]
    if native:
        offset=log.stat().st_size
        press(send_input,'l',page=True,cmd=True)
        observe(lambda:options(offset,base+'/notes',0),'Address field focus')
        for ch in 'shore':
            press(send_input,ch)
            time.sleep(.05)
        rendered=observe(lambda:options(offset,'shore',0),'All five characters entered')['titles']
        assert rendered==['shore',*expected],rendered
        for key,n in [('Up',7),('Down',0),('Down',1)]:
            offset=log.stat().st_size
            press(send_input,key)
            observe(lambda:options(offset,'shore',n),'Arrow selection '+str(n))
        press(send_input,'Enter')
    else:
        rendered=json.loads(reference('ADDRESS_CHOOSE','ADDRESS_CHOSEN '))
        assert len(rendered)==8 and all(title in label for title,label in zip(expected,rendered[1:])),rendered
    observe(lambda:'/survey?map' in site.address_loads,'Bookmark navigation load receipt')
    return dict(historyEntries=400,options=8,choiceTitles=expected,highlights=[0,7,0,1],
                loaded='/survey?map',actionSeconds=round(time.monotonic()-started,3))


@contextmanager
def development_server():
    for port in (5174,5173,4173,4321,3001,3000,8000,8080):
        try:
            http=ThreadingHTTPServer(('127.0.0.1',port),KeyboardSite)
            break
        except OSError:
            continue
    else:
        raise RuntimeError("No free loopback development port for the fixture")
    with http:
        http.keys, http.requests, http.frame_sizes, http.page_clicks = [], [], [], 0
        http.address_loads = []
        thread=Thread(target=http.serve_forever,daemon=True)
        thread.start()
        try: yield port
        finally: http.shutdown(); thread.join()


def exercise(binary,worker,home,site,port,out):
    project,agent,profile,session=fixture(home,site.server_port)
    session.write_text(session.read_text().replace('Project evidence','海岸观察')
        .replace('Which file contains the project evidence?','帮我找出上次保存的海岸样地图。')
        .replace('The file is evidence.txt. It contains PI_NATIVE_FILE_41.','可以在浏览器地址栏输入 shore，再选择已收藏的样地图。'))
    base=f'http://127.0.0.1:{site.server_port}'
    entries, saved=visits(base),bookmarks(base)
    (profile/'browser-bookmarks.json').write_text(json.dumps(saved,ensure_ascii=False))
    (home/'visits.json').write_text(json.dumps(entries,ensure_ascii=False))
    env=dict(fixture_env(agent),HOME=str(home),XDG_CONFIG_HOME=str(home/'.config'),
             PI_DESKTOP_E2E='1',PI_DESKTOP_E2E_PROJECT=str(project))
    seed=subprocess.run(['node',ROOT/'native/qa/browser_address_seed.cjs',home],cwd=ROOT,env=env,
                        text=True,capture_output=True,timeout=45)
    if seed.returncode: raise RuntimeError(seed.stderr[-1800:])
    legacy=json.loads(seed.stdout)
    assert legacy['entries']==400 and len(legacy['options'])==8
    assert (profile/'Local Storage/leveldb/CURRENT').is_file()
    history=profile/'native-browser/history.json'
    assert not history.exists()
    prefs=profile/'pi-desktop.json'
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()),theme='system',language='zh')))
    set_window(profile,dict(X=36,Y=60,Width=1230,Height=720))
    screen=home/'window.png'
    env={'PI_DESKTOP_RUNTIME':str(worker),'PI_DESKTOP_QA_WINDOW_CAPTURE':str(screen)}
    result={}
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        ui=Native(proc,log,screen)
        def key(name,**opts): press(lambda cmd:send(proc,cmd),name,**opts)
        def see(fn,label): return browser(proc,log,fn,label)
        def dropdown(query):
            send(proc,'SELECT_ALL');send(proc,'TYPE '+query)
            return see(lambda s:s['address']==query and s['addressList']['open'],'Address options '+query)['addressList']
        def go(url):
            return see(lambda s:s['url']==url and s['loaded'] and s['childVisible'],url)
        if not Shell(proc,log).widths()['stage']:
            current(proc,log,'浏览器',click=True)
        see(lambda s:s['addressList']['visits']==400 and f'http://localhost:{port}' in s['addressList']['servers'],
            'Imported visits and local development service')
        result['imported']=len(json.loads(history.read_text()))
        assert json.loads(history.read_text())[0]['title']==entries[0]['title']
        home_lumas, popup_lumas={},{}
        def capture(name,mode):
            path=out/(name+'-zh-'+mode+'.png')
            ui.capture(path)
            with Image.open(path) as im:
                assert im.width>=1100 and im.height>=650
                return round(ImageStat.Stat(im.convert('L').crop((20,7,im.width-20,36))).mean[0],2)
        for mode in ('light','dark'):
            ui.theme(mode)
            home_lumas[mode]=capture('new-tab',mode)
        assert home_lumas['light']-home_lumas['dark']>75
        def first_tiles():
            return [point(proc,log,v['title']) for v in entries[:3]]
        before=first_tiles()
        assert before[0][0]<before[1][0]<before[2][0] and len({p[1] for p in before})==1,before
        shell=Shell(proc,log)
        width=round(shell.widths()['right'][2])
        shell.right(385,label='调整右面板宽度')
        after=first_tiles()
        assert after[0][0]<after[1][0] and after[0][0]==after[2][0] and after[1][1]<after[2][1],after
        assert after[1][0]<shell.widths()['windowWidth']
        ui.capture(out/'new-tab-zh-narrow.png')
        shell.right(width,label='调整右面板宽度')
        result['responsiveColumns']=[3,2]
        addr='地址或搜索'
        anote=base+'/notes'; survey=base+'/survey'
        first=page(proc,log,anote,'海岸观察手记',addr)['id']
        key('t',cmd=True,page=True)
        see(lambda s:s['tabs']==2 and s['addressFocused'],'New tab owns address')
        second=page(proc,log,survey,'潮池调查',addr)['id']
        assert second!=first
        requests=len(site.requests)
        key('l',cmd=True,page=True)
        see(lambda s:s['addressFocused'],'Select address from web page')
        list_=dropdown('海岸观察')
        assert list_['choices'][1]['kind']==f'Tab({first})'
        key('Down')
        see(lambda s:s['addressList']['highlight']==1,'Highlight existing tab')
        key('Enter')
        assert go(anote)['id']==first and len(site.requests)==requests
        result['existingTabNoReload']=True
        key('l',cmd=True,page=True)
        see(lambda s:s['addressFocused'],'Select address before clearing the draft')
        send(proc,'SELECT_ALL');send(proc,'BACKSPACE')
        see(lambda s:s['address']=='' and not s['addressList']['open'],'Empty address draft')
        key('Enter')
        see(lambda s:s['url']==anote and s['address']=='' and s['addressFocused'],'Empty Enter preserves the page')
        key('Escape')
        see(lambda s:s['url']==anote and s['childVisible'] and not s['addressFocused'],'Cancel empty draft')
        assert len(site.requests)==requests
        result['emptyAddressKeptPage']=True
        for mode in ('light','dark'):
            ui.theme(mode)
            key('l',cmd=True,page=True)
            see(lambda s:s['addressFocused'],'Focus address')
            choices=dropdown('shore')['choices']
            assert [c['kind'] for c in choices]==['Search','Bookmark']+['History']*6,choices
            assert all(c['title'] in original for c,original in zip(choices[1:],legacy['options'][1:]))
            key('Up')
            see(lambda s:s['addressList']['highlight']==7 and s['addressList']['preview'] and not s['childVisible'],
                'Wrapped selection on live page preview')
            popup_lumas[mode]=capture('address',mode)
            key('Down')
            see(lambda s:s['addressList']['highlight']==0,'Wrapped back to first row')
            key('Escape')
            see(lambda s:s['url']==anote and s['childVisible'] and not s['addressList']['open'],'Escape restores original page')
        assert popup_lumas['light']-popup_lumas['dark']>75
        result['appearances']={'newTab':home_lumas,'address':popup_lumas}
        result['options']=[dict(kind=c['kind'],title=c['title']) for c in choices]
        key('l',cmd=True,page=True)
        see(lambda s:s['addressFocused'],'Focus for pointer')
        dropdown('shore')
        current(proc,log,'Address suggestion 2',click=True)
        assert go(saved[0]['url'])['id']==first
        key('t',cmd=True,page=True)
        see(lambda s:s['url']=='about:blank' and s['tabs']==3,'Recent visits on new tab')
        current(proc,log,'Remove history URL '+saved[0]['url'],click=True)
        wait_for(lambda:all(v['url']!=saved[0]['url'] for v in json.loads(history.read_text())),proc,'Removed visit persisted',log)
        # The separate new-tab search field supports normal address entry.
        current(proc,log,'搜索或输入网址',click=True)
        send(proc,'TYPE '+base+'/notes?start');send(proc,'ENTER')
        go(base+'/notes?start')
        current(proc,log,'新建隐私标签页',click=True)
        private=base+'/notes?private'
        page(proc,log,private,'海岸观察手记',addr)
        assert all(v['url']!=private for v in json.loads(history.read_text()))
        close_window(proc)
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        if not Shell(proc,log).widths()['stage']:
            current(proc,log,'浏览器',click=True)
        browser(proc,log,lambda s:s['addressList']['visits']>390,'Reopened local visit history')
        final=json.loads(history.read_text())
        assert not {private,saved[0]['url']} & {v['url'] for v in final}
        assert any(v['url']==base+'/notes?start' for v in final)
        current(proc,log,'地址或搜索',click=True)
        send(proc,'TYPE localhost')
        local=browser(proc,log,lambda s:any(c['kind']=='DevServer' and c['url']==f'http://localhost:{port}'
                                           for c in s['addressList']['choices']),'Development server in address list')
        n=next(i for i,c in enumerate(local['addressList']['choices'],1)
               if c['kind']=='DevServer' and c['url']==f'http://localhost:{port}')
        current(proc,log,f'Address suggestion {n}',click=True)
        browser(proc,log,lambda s:s['url'].rstrip('/')==f'http://localhost:{port}'
                and s['title']=='Field notes' and s['childVisible'],'Development site loaded')
        result.update(removedVisitStayedRemoved=True,privateUrlAbsent=True,newTabSearchNavigated=True,
                      savedVisits=len(final),localServerNavigated=True)
        close_window(proc)
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()),language='en')))
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        open_panel_settings(proc,log)
        current(proc,log,'Browser clear data',click=True)
        current(proc,log,'Browser confirm clear',click=True)
        wait_for(lambda:json.loads(history.read_text())==[],proc,'Clearing history from Settings',log)
        close_window(proc)
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        if not Shell(proc,log).widths()['stage']:
            current(proc,log,'Browser',click=True)
        browser(proc,log,lambda s:s['addressList']['visits']==0,'Empty history after restart')
        current(proc,log,'Address or search',click=True)
        send(proc,'TYPE shore')
        browser(proc,log,lambda s:[c['kind'] for c in s['addressList']['choices']]==['Search','Bookmark'],
                'Only the retained bookmark matches after clearing history')
        assert json.loads(history.read_text())==[]
        result['clearSurvivedRestartAndKeptBookmarks']=True
        close_window(proc)
    return result


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('binary','worker','out'): p.add_argument(name,type=Path)
    a=p.parse_args();out=a.out.resolve();out.mkdir(parents=True,exist_ok=True)
    with server() as site, development_server() as port,tempfile.TemporaryDirectory(prefix='pi-address-') as tmp:
        result=exercise(a.binary.resolve(),a.worker.resolve(),Path(tmp),site,port,out)
    (out/'workflow.json').write_text(json.dumps(result,indent=2,ensure_ascii=False)+'\n')
    print('PASS: original suggestion order, Chromium history migration, themed live windows, keyboard, pointer, privacy and relaunch')

if __name__=='__main__': main()
