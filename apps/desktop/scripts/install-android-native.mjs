// Tauri's Android Gradle project is generated, not committed.
// Run after android init and before building; safe to repeat.
import {mkdirSync,copyFileSync,existsSync,readFileSync,writeFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
const root=fileURLToPath(new URL('../',import.meta.url));
const app=join(root,'src-tauri','gen','android','app');
const gradle=join(app,'build.gradle.kts');
if(!existsSync(gradle))throw new Error('Run tauri android init first');
for(const [pkg,names] of [['nativepdf',['PdfPlugin.kt']],['nativeaudio',['AudioPlugin.kt','PlaybackService.kt']]]){
 const dest=join(app,'src','main','java','ru','vernoda','homelibrary',pkg);
 mkdirSync(dest,{recursive:true});
 for(const name of names)copyFileSync(join(root,'android-native',name),join(dest,name));
}
const dependencyMarker='// HomeLibrary Media3 (tracked native adapter)';
let g=readFileSync(gradle,'utf8');
if(!g.includes(dependencyMarker)){
 if(!/\bdependencies\s*\{/.test(g))throw new Error('Generated Android Gradle dependencies block missing');
 g=g.replace(/\bdependencies\s*\{/,m=>m+'\n    '+dependencyMarker+'\n    implementation("androidx.media3:media3-exoplayer:1.9.3")\n    implementation("androidx.media3:media3-session:1.9.3")');
 writeFileSync(gradle,g);
}
const manifest=join(app,'src','main','AndroidManifest.xml');
let xml=readFileSync(manifest,'utf8');
for(const permission of ['android.permission.INTERNET','android.permission.FOREGROUND_SERVICE','android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK','android.permission.WAKE_LOCK']){
 if(!xml.includes('android:name="'+permission+'"')){
  if(!/<application\b/.test(xml))throw new Error('Generated Android manifest application missing');
  xml=xml.replace(/<application\b/,'<uses-permission android:name="'+permission+'" />\n    <application');
 }
}
const service='ru.vernoda.homelibrary.nativeaudio.PlaybackService';
if(!xml.includes('android:name="'+service+'"')){
 if(!xml.includes('</application>'))throw new Error('Generated Android manifest application end missing');
 xml=xml.replace('</application>',`    <service android:name="${service}"
            android:exported="false" android:foregroundServiceType="mediaPlayback">
            <intent-filter><action android:name="androidx.media3.session.MediaSessionService" /></intent-filter>
        </service>
    </application>`);
}
writeFileSync(manifest,xml);
console.log('Installed tracked HomeLibrary Android PDF and Media3 adapters');
