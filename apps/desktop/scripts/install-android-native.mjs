// Tauri's Android Gradle project is generated, not committed.
// Copy tracked native sources after android init and before building.
import {mkdirSync,copyFileSync,existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
const root=fileURLToPath(new URL('../',import.meta.url));
const app=join(root,'src-tauri','gen','android','app');
if(!existsSync(join(app,'build.gradle.kts')))throw new Error('Run tauri android init first');
const dest=join(app,'src','main','java','ru','vernoda','homelibrary','nativepdf');
mkdirSync(dest,{recursive:true});
copyFileSync(join(root,'android-native','PdfPlugin.kt'),join(dest,'PdfPlugin.kt'));
console.log('Installed tracked HomeLibrary Android PDF adapter');
