// Einstieg: Anmeldung, Menü, Seitenwechsel, regelmäßiges Aktualisieren
import{tr,setLang,setLook}from'./i18n.js';
import{field,setKey,clockHint,isJava,web,$,h,raw,versionText,api,ApiError,session,isAdmin,icon,go,serverPath,gameOf,cover,lamp,usage,meter,controls,playersText,stateClass,gb}from'./ui.js';
import{serverPage}from'./server.js';
import{addPage}from'./add.js';
import{usersPage,accountPage,steamPage,cursePage,auditPage,httpsPage,guardPage,settingsPage}from'./admin.js';

addEventListener('unhandledrejection',e=>{if(e.reason instanceof ApiError)e.preventDefault()}); // Meldung steht schon da

const settings={__proto__:null,benutzer:[usersPage,'Benutzer'],zugriff:[httpsPage,'Zugriff von außen'],netzschutz:[guardPage,'Netzschutz'],steam:[steamPage,'Steam-Konto'],curseforge:[cursePage,'CurseForge'],protokoll:[auditPage,'Protokoll']};
const adminPages={__proto__:null,neu:[addPage,'Neuer Server'],einstellungen:[tab=>settingsPage(settings,tab),'Einstellungen']};
const pages={__proto__:null,konto:[accountPage,'Mein Konto']};
const parts=()=>location.hash.replace(/^#\/?/,'').split('/').map(x=>{try{return decodeURIComponent(x)}catch{return x}});
let page={},shown='';const games=Object.create(null);

function menu(){const [a,b]=parts(),side=$('side'),link=(path,on,...kids)=>h('a',{href:'#'+path,'aria-current':on?'page':null},...kids);
const items=[link('/',false,h('img',{src:'/name.svg',alt:'InstanceForge'})),link('/',a=='','Übersicht'),
session.servers.length>0&&h('p',{},'Server'),...session.servers.map(s=>link(serverPath(s.name),a=='server'&&b==s.name,h('span',{class:'dot '+stateClass(s.state)}),h('span',{class:'name'},raw(s.name)))),
isAdmin()&&link('/neu',a=='neu',icon('plus'),'Neuer Server'),h('span',{class:'rest'}),
h('p',{},raw(session.me.name)),isAdmin()&&link('/einstellungen',a=='einstellungen','Einstellungen'),link('/konto',a=='konto','Mein Konto'),h('button',{onclick:async()=>{await api('/api/logout',{});setKey('');location.replace('/')}},'Abmelden'),h('small',{class:'version'},`Version ${session.me.version}`),session.update&&h('button',{class:'update',onclick:()=>news(session.update)},`Version ${session.update.version} verfügbar`)].filter(Boolean);
items[0].className='brand';
const key=JSON.stringify([a,b,session.update?.version,session.servers.map(s=>[s.name,stateClass(s.state)])]);if(side.dataset.key!=key){const old=side.scrollTop,f=side.contains(document.activeElement)?[...side.children].indexOf(document.activeElement):-1;side.dataset.key=key;side.replaceChildren(...items);side.scrollTop=old;if(f>=0)side.children[f]?.focus()}}
/// Neue Version: Das Panel kann sich nicht selbst aktualisieren, also zeigt es den Befehl
function news(u){const d=$('ask'),cmd=h('input',{readOnly:true,value:u.command,spellcheck:false,onfocus:()=>cmd.select()});d.onclose=null;
d.replaceChildren(h('h2',{},`Version ${u.version} ist da`),h('p',{},'Führe diesen Befehl auf dem Rechner aus, auf dem das Panel läuft. Laufende Server, Welten und Konten bleiben.'),field('Befehl zum Aktualisieren',cmd),
h('div',{class:'actions'},h('a',{class:'button',href:u.url,target:'_blank',rel:'noopener'},'Was ist neu?'),h('button',{class:'primary',onclick:()=>d.close()},'Schließen')));d.showModal()}
async function lookForUpdate(){if(!isAdmin())return;const u=await api('/api/update',null,{quiet:true}).catch(()=>null);if(u){session.update=u.version?u:null;menu()}}
function drawer(on){$('side').classList.toggle('open',on);$('burger').setAttribute('aria-expanded',on)}

function overview(){const list=h('div',{class:'servers'}),none=h('div',{class:'empty'},isAdmin()?['Noch keine Server. ',h('a',{href:'#/neu'},'Ersten Server erstellen')]:'Für dich ist noch kein Server freigegeben. Das macht ein Admin beim jeweiligen Server unter „Einstellungen“.'),cpu=meter('CPU'),ram=meter('RAM'),disk=meter('Festplatte'),rows=new Map(),box=h('section',{class:'meters',style:'margin-bottom:28px','aria-label':'Auslastung des Rechners'},cpu.e,ram.e,disk.e);
function row(s){const l=lamp(),u=usage(),c=controls(s.name,refresh),v=h('small'),p=h('small'),e=h('article',{class:'server'},h('a',{href:'#'+serverPath(s.name),tabIndex:-1,'aria-hidden':'true'},cover(gameOf(s))),h('div',{},h('a',{class:'title',href:'#'+serverPath(s.name)},raw(s.name)),v),h('div',{class:'state'},l.e,p),u.e,c.e);
return{e,set(s){l.set(s.state);u.set(s);c.set(s.state,s.rights);v.textContent=versionText(s.ver);const bad=s.state=='stopped'&&s.problem;p.textContent=bad?tr(s.no_room?'Speicherplatz voll':'RAM reichte nicht'):playersText(s.players)||(s.port?`Port ${s.port}`:'');p.title=bad?tr(bad):s.players?.names?.join(', ')||'';p.classList.toggle('error',!!bad);e.classList.toggle('off',s.state=='stopped')}}}
function paint(){const l=session.servers,names=new Set(l.map(s=>s.name));for(const[n,r]of rows)if(!names.has(n)){r.e.remove();rows.delete(n)}
l.forEach((s,i)=>{let r=rows.get(s.name);if(!r)rows.set(s.name,r=row(s));r.set(s);if(list.children[i]!=r.e)list.insertBefore(r.e,list.children[i]||null)});list.hidden=!l.length;none.hidden=!!l.length}
async function stats(){const s=await api('/api/stats',null,{quiet:true}),of=x=>`${gb(x[0])} von ${gb(x[1])} GB`;cpu.set(s.cpu,`${s.cpu.toFixed(0)} % von ${s.cores} Kernen`);ram.set(100*s.ram[0]/s.ram[1],of(s.ram));disk.set(100*s.disk[0]/s.disk[1],of(s.disk))}
paint();if(isAdmin())stats().catch(()=>{});
return{e:h('div',{},h('div',{class:'head'},h('h1',{},'Server'),isAdmin()&&h('a',{class:'button',href:'#/neu'},icon('plus'),'Neuer Server')),isAdmin()&&box,list,none),paint,tick:isAdmin()?stats:null}}

async function refresh(){session.servers=await api('/api/servers',null,{quiet:true});menu();page.paint?.()}

async function route(){if(web.old)return location.reload();const [a,b,c]=parts(),key=location.hash;drawer(false);
if(a=='server'&&(!session.servers.some(s=>s.name==b)||shown.split('/')[1]!='server'))await refresh();
if(key!=location.hash)return;
const s=a=='server'?session.servers.find(s=>s.name==b):null,p=pages[a]||isAdmin()&&adminPages[a];
if(settings[a]&&isAdmin())return go('/einstellungen/'+a); // Adressen von früher
if(a&&!s&&!p)return go('/');
const game=s&&!isJava(s)?games[s.name]??=await api(`/api/servers/${encodeURIComponent(s.name)}/game`,null,{quiet:true}).catch(()=>({})):{};if(key!=location.hash)return;
shown=key.replace('#','')||'/';page=s?serverPage(s,c,game):p?p[0](b):overview();page.rights=s?.rights.join();page.server=s?.name;
document.title=(s?s.name:tr(p?(a=='einstellungen'&&settings[b]||p)[1]:'Übersicht'))+' – InstanceForge';$('page').replaceChildren(page.e);menu();$('page').querySelector('.tabs [aria-current]')?.scrollIntoView({inline:'center'});scrollTo(0,0);if(s)page.tick().catch(()=>{});}

let polling=false;
async function poll(){if(polling||!session.me||document.hidden)return;polling=true;
try{const p=page;await Promise.all([refresh(),p.tick?.().catch(()=>{})]);
if(p==page&&p.server){const s=session.servers.find(s=>s.name==p.server);if(!s)go('/');else if(s.rights.join()!=p.rights){delete games[s.name];await route()}}}catch{}finally{polling=false}}

async function start(){const me=await api('/api/me',null,{quiet:true});setLook(me.mode,me.color);if(setLang(me.lang))return;session.me=me;await refresh();$('login').hidden=true;$('app').hidden=false;await route();lookForUpdate()}

for(const e of $('login').querySelectorAll('h1,label,button'))e.firstChild.data=tr(e.firstChild.data);$('burger').ariaLabel=tr('Menü');$('side').ariaLabel=tr('Hauptmenü');
$('burger').append(icon('menu'));$('burger').onclick=()=>drawer(!$('side').classList.contains('open'));
$('login').onsubmit=async e=>{e.preventDefault();const f=e.target,err=f.querySelector('.error'),b=f.querySelector('button'),code=f.elements.code,ask=on=>{code.closest('label').hidden=!on;code.required=on;code.value='';if(on)code.focus()};b.disabled=true;err.hidden=true;
try{const r=await api('/api/login',{name:f.elements.name.value,password:f.elements.password.value,code:code.value},{quiet:true});if(r.code)return ask(true);setKey(r.key);f.reset();ask(false);await start()}
catch(x){const hint=code.required&&x.status==401&&tr(clockHint());err.textContent=x.status?tr(x.message)+'.'+(hint?' '+hint:''):tr('Das Panel ist nicht erreichbar.');err.hidden=false;if(code.required){code.value='';code.focus()}}finally{b.disabled=false}};
addEventListener('hashchange',()=>session.me&&route());addEventListener('visibilitychange',poll);
setInterval(poll,2500);setInterval(()=>session.me&&lookForUpdate(),3600000);
start().catch(()=>{$('login').hidden=false;$('login').elements.name.focus()});
