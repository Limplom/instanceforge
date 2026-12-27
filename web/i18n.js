// Sprache der Oberfläche. Im Code stehen die deutschen Texte, sie sind zugleich die Schlüssel in lang-<Sprache>.json,
// die Texte aus den Spielbeschreibungen in games-<Sprache>.json. Gibt es die nicht, erscheinen sie auf Englisch.
// {0} steht im Schlüssel für einen eingesetzten Wert. {t0} in der Übersetzung übersetzt auch diesen Wert.
export const LANGS={de:'Deutsch',en:'English',fr:'Français',es:'Español',pl:'Polski',tr:'Türkçe'};
const auto=()=>navigator.languages.map(l=>l.slice(0,2)).find(l=>LANGS[l])||'de';
const stored=k=>{try{return localStorage.getItem(k)||''}catch{return''}},store=(k,v)=>{try{localStorage.setItem(k,v)}catch{}};
export const chosen=()=>LANGS[stored('lang')]?stored('lang'):'';
export let lang=chosen()||auto();
let dict={},patterns=[];
if(lang!='de')try{const load=async f=>{const r=await fetch(`/${f}.json`);if(!r.ok)throw 0;return r.json()},[games,own]=await Promise.all([load('games-en'),load('lang-'+lang)]);dict={...games,...own};
patterns=Object.keys(dict).filter(k=>/\{\d\}/.test(k)).map(k=>({text:dict[k],order:[...k.matchAll(/\{(\d)\}/g)].map(m=>m[1]),size:k.replace(/\{\d\}/g,'').length,
find:new RegExp('^'+k.split(/\{\d\}/).map(x=>x.replace(/[.*+?^${}()|[\]\\]/g,'\\$&')).join('([^]*?)')+'$')})).sort((a,b)=>b.size-a.size)}catch{lang='de'}
document.documentElement.lang=lang;

/// Text übersetzen. Unbekanntes bleibt, wie es ist.
const seen=new Map();
export function tr(text){if(lang=='de'||typeof text!='string'||!text)return text;
if(Object.hasOwn(dict,text))return dict[text];
const core=text.trim();if(core!=text)return core?text.replace(core,()=>tr(core)):text;
let out=seen.get(text);if(out!=null)return out;out=text;
for(const p of patterns){const m=text.match(p.find);if(!m)continue;const part=n=>m[p.order.indexOf(n)+1]??'';out=p.text.replace(/\{(t?)(\d)\}/g,(_,t,n)=>t?each(part(n)):part(n));break}
if(seen.size>4000)seen.clear();seen.set(text,out);return out}

// Eingesetzter Wert, auch als Aufzählung: „+Starten, −Stoppen“, „map: Passwort geändert“
function each(s){const t=tr(s);return t!=s?t:s.split(', ').map(x=>{const[,sign,text]=x.match(/^([+−]|[^:]+: )?([^]*)$/);return(sign||'')+tr(text)}).join(', ')}

/// Sprache dieses Profils übernehmen. Leer: wie der Browser. Eine andere als die geladene braucht die Seite neu.
export function setLang(l){store('lang',LANGS[l]?l:'');if((LANGS[l]?l:auto())!=lang){location.reload();return true}}

// Aussehen: Helligkeit und Farbthema, die Farben selbst stehen in app.css
export const MODES={'':'Wie das Gerät',hell:'Hell',dunkel:'Dunkel',schwarz:'Tiefschwarz'};
export const COLORS={'':'Kiefer',ozean:'Ozean',lavendel:'Lavendel',beere:'Beere',kupfer:'Kupfer',graphit:'Graphit',kontrast:'Hoher Kontrast'};
export function setLook(mode,color){for(const[k,v,all]of[['mode',mode,MODES],['color',color,COLORS]]){const x=v&&Object.hasOwn(all,v)?v:'';store(k,x);if(x)document.documentElement.dataset[k]=x;else delete document.documentElement.dataset[k]}}
setLook(stored('mode'),stored('color'));
