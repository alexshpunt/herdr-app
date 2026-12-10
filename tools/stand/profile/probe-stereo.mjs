import { pathToFileURL } from 'node:url';

try {
  await import(pathToFileURL(process.argv[2]).href);
  console.log('Stereo pane runtime imported');
} catch (error) {
  console.log(String(error?.stack ?? error));
}
