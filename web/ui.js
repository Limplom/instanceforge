// Bausteine für alle Seiten: Elemente, Anfragen, Meldungen, Rückfragen
import{games,art,LOADER,NATIVE}from'./games.js';
import{tr,lang}from'./i18n.js';

export const session={me:null,servers:[]};
export const isAdmin=()=>session.me?.role=='admin';
export const $=id=>document.getElementById(id);
export const go=path=>{if(location.hash=='#'+path)dispatchEvent(new Event('hashchange'));else location.hash=path};
export const serverPath=(name,tab='')=>`/server/${encodeURIComponent(name)}${tab?'/'+tab:''}`;

// h('button',{class:'primary',onclick:fn},'Text'): Text landet immer als Text, nie als HTML, und wird übersetzt.
// Namen und anderes, was von Menschen oder Servern stammt, gehört in raw(…).
const SPOKEN=['title','placeholder','aria-label','ariaLabel'];
// Unsichtbare Zeichen, die die Leserichtung umdrehen, werden sichtbar: Sonst sieht „exe.jar“ wie „raj.exe“ aus
export const plain=x=>typeof x=='string'?x.replace(/[\u202a-\u202e\u2066-\u2069]/g,'\ufffd'):x;
export const raw=x=>document.createTextNode(plain(x)??'');
export const option=(text,value)=>new Option(tr(text),value??text);
/// Text eines Elements setzen, übersetzt und nur, wenn er sich ändert
export const say=(e,text)=>{const t=plain(tr(text))??'';if(e.textContent!=t)e.textContent=t};
export function h(tag,props,...kids){const e=document.createElement(tag);
for(let[k,v]of Object.entries(props||{})){if(v==null||v===false&&k!='spellcheck')continue;if(SPOKEN.includes(k))v=plain(tr(v));if(k in e&&k!='list'&&k!='form')e[k]=v;else e.setAttribute(k=='class'?'class':k,v===true?'':v)}
if(props?.class)e.className=props.class;
e.append(...kids.flat().filter(x=>x!=null&&x!==false).map(x=>plain(tr(x))));return e}

const shapes={start:'M7 4.5v15l12-7.5z',stop:'M6 6h12v12H6z',restart:'M20 11a8 8 0 1 0-2.3 6.3M20 4v7h-7',menu:'M4 7h16M4 12h16M4 17h16',plus:'M12 5v14M5 12h14',next:'M9 5l7 7-7 7',folder:'M3 6.5h6l2 2.5h10v10H3z',file:'M6 3h8l4 4v14H6zM14 3v4h4'};
export function icon(name){const s=document.createElementNS('http://www.w3.org/2000/svg','svg'),p=document.createElementNS(s.namespaceURI,'path');s.setAttribute('viewBox','0 0 24 24');s.setAttribute('class','i'+(name=='start'||name=='stop'?' full':''));s.setAttribute('aria-hidden','true');p.setAttribute('d',shapes[name]);s.append(p);return s}

export function toast(text,bad){const t=h('div',{class:'toast'+(bad?' bad':'')},text);$('toasts').append(t);setTimeout(()=>t.remove(),bad?8000:3500)}

export class ApiError extends Error{constructor(status,text){super(text);this.status=status}}
/// Nach einem Update des Panels passt ein offener Tab nicht mehr zum Server. Neu geladen wird erst beim Seitenwechsel, damit nichts Getipptes verloren geht
export const web={old:false};let seen;
function checkWeb(r){const v=r.headers.get('x-web');if(!v||web.old)return;seen??=v;if(v!=seen){web.old=true;toast('Das Panel wurde aktualisiert. Bitte lade die Seite neu.')}}
/// Zweiter Schlüssel der Sitzung. Das Cookie bekämen auch Webseiten auf anderen Ports dieses Rechners, den Speicher nicht
let held='';const key=()=>{try{return localStorage.getItem('key')||held}catch{return held}};
export const setKey=k=>{held=k;try{k?localStorage.setItem('key',k):localStorage.removeItem('key')}catch{}};
/// Uhr des Panels und dieses Geräts bei der letzten Antwort
const clock={own:0,here:0};
/// Text, wenn beide auseinandergehen: Dann passt kein Code aus der App, auch wenn er richtig abgetippt ist
export const clockHint=()=>{const time=t=>new Date(t).toLocaleString(lang,{dateStyle:'short',timeStyle:'medium'});return clock.own&&Math.abs(clock.own-clock.here)>30000?`Die Uhren gehen auseinander: Auf dem Rechner mit dem Panel ist es ${time(clock.own)}, auf diesem Gerät ${time(clock.here)}. Codes aus der App passen erst, wenn beide stimmen.`:''};
export async function api(url,body,{quiet}={}){const o={headers:{'X-Panel':'1','X-Key':key()}};
if(body){o.method='POST';if(body instanceof FormData)o.body=body;else{o.body=JSON.stringify(body);o.headers['Content-Type']='application/json'}}
let r;try{r=await fetch(url,o)}catch{if(!quiet)toast('Das Panel ist nicht erreichbar. Prüfe die Verbindung und versuch es noch einmal.',true);throw new ApiError(0,'nicht erreichbar')}
checkWeb(r);clock.own=Date.parse(r.headers.get('date'))||0;clock.here=Date.now();const j=await r.json().catch(()=>({}));
if(!r.ok){if(r.status==401&&url!='/api/login'){if(session.me)location.reload()}else if(!quiet)toast(j.error||`Fehler ${r.status}`,true);throw new ApiError(r.status,j.error||`Fehler ${r.status}`)}
return j}

/// Rückfrage vor Aktionen, die etwas ersetzen oder löschen. Mit name geht es erst weiter, wenn er genau so eingetippt ist
export function ask(title,text,label,danger,name){const d=$('ask');return new Promise(done=>{const end=v=>{d.onclose=null;d.close();done(v)};
const go=h('button',{class:'primary'+(danger?' danger':''),disabled:!!name},label),i=name&&h('input',{autocomplete:'off',autocapitalize:'off',spellcheck:false,oninput:()=>{go.disabled=i.value.trim()!=name}});
d.replaceChildren(form({},()=>{if(!go.disabled)end(true)},h('h2',{},title),h('p',{},text),i&&field(`Gib zur Bestätigung „${name}“ ein`,i),h('div',{class:'actions'},h('button',{type:'button',onclick:()=>end(false)},'Abbrechen'),go)));
d.onclose=()=>done(false);d.showModal();i?.focus()})}

/// Fragt nach einer Zeile Text, null bei Abbruch
export function prompt_(title){const d=$('ask'),i=h('input',{required:true,maxLength:200,'aria-label':title});return new Promise(done=>{const end=v=>{d.onclose=null;d.close();done(v)};
d.replaceChildren(form({class:'stack'},()=>end(i.value),h('h2',{},title),h('div',{class:'inline'},i),h('div',{class:'actions'},h('button',{type:'button',onclick:()=>end(null)},'Abbrechen'),h('button',{class:'primary'},'Senden'))));d.onclose=()=>done(null);d.showModal();i.focus()})}

export const playersText=p=>p?tr(p.max?`${p.online} von ${p.max} Spielern`:`${p.online} Spieler`):'';
/// „Version 1.21 · Build 5“: jeden Teil für sich übersetzen
export const versionText=v=>(v||'').split(' · ').map(tr).join(' · ');

/// Sperrt den Knopf, solange die Arbeit läuft
export async function work(button,label,fn){const old=[...button.childNodes];button.disabled=true;if(label)button.textContent=tr(label);try{return await fn()}finally{button.disabled=false;button.replaceChildren(...old)}}

/// Hinweis unter dem Feld „RAM in GB“
export const ramHint=(key,steam)=>[games[key]?.ram&&tr(`Empfohlen: ab ${games[key].ram} GB.`),steam&&tr('Leer: keine Grenze')].filter(Boolean).join(' ')||null;
/// Passwortfeld mit Knopf zum Ansehen. Nach dem Absenden ist es wieder verdeckt
export const secret=i=>{const set=on=>{i.type=on?'text':'password';say(eye,on?'Verbergen':'Zeigen')},eye=h('button',{type:'button',onclick:()=>{set(i.type=='password');i.form?.addEventListener('reset',()=>set(false),{once:true})}},'Zeigen');return h('span',{class:'combo'},i,eye)};
export const field=(label,input,hint)=>h('label',{class:'field'},label,input,hint&&h('small',{},hint));
export const check=(label,props,hint)=>{const input=h('input',{type:'checkbox',...props});return Object.assign(h('label',{class:'check'},input,h('span',{},label,hint&&h('small',{},hint))),{input})};
export const panel=(title,...kids)=>h('section',{class:'panel'},title&&h('h2',{},title),...kids);
export const form=(props,fn,...kids)=>h('form',{...props,onsubmit:e=>{e.preventDefault();fn(e)}},...kids);
export const filePick=(label,accept,fn)=>h('label',{class:'button file'},label,h('input',{type:'file',accept,onchange:async e=>{const i=e.target,f=i.files[0];if(!f)return;i.disabled=true;i.parentNode.classList.add('busy');try{await fn(f)}finally{i.value='';i.disabled=false;i.parentNode.classList.remove('busy')}}}));
export const upload=(file,extra={})=>{const f=new FormData();for(const k in extra)f.append(k,extra[k]);f.append('file',file);return f};

export const gb=x=>new Intl.NumberFormat(lang,{maximumFractionDigits:1}).format(x/1073741824);
export const count=x=>new Intl.NumberFormat(lang).format(x);
export const short=x=>new Intl.NumberFormat(lang,{notation:'compact',maximumFractionDigits:1}).format(x);

export const gameOf=s=>s.game||(s.type!='steam'?s.type:Object.keys(games).find(k=>games[k].appid==s.appid)||'steam');
export function cover(key){const g=games[key]||games.steam,src=['/img/'+key],i=h('img',{alt:'',loading:'lazy'});
if(g.img)src.push(typeof g.img=='string'?g.img:`https://cdn.cloudflare.steamstatic.com/steam/apps/${g.img}/header.jpg`);src.push(art(key));
i.onerror=()=>{if(src.length)i.src=src.shift()};i.src=src.shift();return h('span',{class:'cover'},i)}

export const states={running:'Läuft',stopped:'Aus',starting:'Startet …',stopping:'Fährt herunter …',restarting:'Startet neu …',installing:'Lädt Serverdateien …',updating:'Sucht nach Updates …',backup:'Backup läuft …',restoring:'Stellt Backup wieder her …'};
export const stateClass=s=>s=='running'||s=='stopped'?'s-'+s:'s-wait';
export function lamp(){const e=h('span',{class:'lamp'});return{e,set(s){const c='lamp '+stateClass(s);if(e.className!=c)e.className=c;say(e,states[s]||s)}}}

export function meter(label){const v=h('span'),i=h('i'),e=h('div',{class:'meter'},h('div',{},h('b',{},label),v),h('div',{class:'track'},i));
return{e,set(pct,text){say(v,text);i.style.width=Math.min(100,pct||0)+'%';i.className=pct>85?'high':''}}}
export function usage(){const c=meter('CPU'),r=meter('RAM'),d=meter('Speicherplatz');r.e.title=tr('Grenze bei Minecraft: eingestellter RAM und 1 GB Reserve für Java');
return{e:h('div',{class:'meters use'},c.e,r.e,d.e),set(s){d.set(s.stored_limit?100*s.stored/s.stored_limit:0,s.stored==null?'–':s.stored_limit?`${gb(s.stored)} von ${gb(s.stored_limit)} GB`:gb(s.stored)+' GB');c.set(s.cpu,s.cpu==null?'–':s.cpu.toFixed(0)+' %');c.e.title=s.cpucores?tr(s.cpucores==1?'Anteil an einem Kern':`Anteil an ${s.cpucores} Kernen`):'';r.set(s.used&&s.limit?100*s.used/s.limit:0,s.used==null?'–':s.limit?`${gb(s.used)} von ${gb(s.limit)} GB`:gb(s.used)+' GB')}}}

/// Starten, Stoppen, Neu starten: nur die Knöpfe, für die das Recht da ist und die gerade etwas bewirken
export function controls(name,after){let state,rights=[],busy=false;
const run=a=>async()=>{busy=true;paint();try{await api(`/api/servers/${encodeURIComponent(name)}/${a}`,{});await after()}finally{busy=false;paint()}};
const b={start:h('button',{class:'primary',onclick:run('start')},icon('start'),'Starten'),stop:h('button',{onclick:run('stop')},icon('stop'),'Stoppen'),restart:h('button',{onclick:run('restart')},icon('restart'),'Neu starten')};
const when={start:['stopped'],stop:['running','starting','restarting'],restart:['running','starting']};
function paint(){for(const k in b){const on=when[k].includes(state);b[k].hidden=!rights.includes(k)||(k=='start'?state!='stopped':state=='stopped');b[k].disabled=busy||!on}}
return{e:h('div',{class:'actions'},...Object.values(b)),set(s,r){state=s;rights=r;paint()}}}

export{LOADER};
/// Server der Java Edition von Minecraft
export const isJava=s=>s.type!='steam'&&!NATIVE.includes(s.type);
/// Hinweis an Spielen, deren Server noch nicht fertig ist
export const beta=key=>games[key]?.experimental&&h('span',{class:'tag'},'Experimentell');
