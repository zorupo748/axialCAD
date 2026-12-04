# Inventario de QA local

La lista procede de las exclusiones de la auditoría. La consulta del catálogo del puente remoto existente devolvió 567 entradas y confirmó los 151 identificadores de esta lista. El registro de `cadcraft-cli commands` confirma 84 comandos de motor entre los pendientes. Las otras 67 entradas se comprueban en la aplicación nativa. El inventario indica el entorno de ejecución pendiente y conserva las exclusiones de MCP.

## Interfaz nativa (67)

- `ribbon`, `ribbonclose`, `ui.animations`, `ui.animations.off`, `ui.animations.on`, `ui.animations.system`
- `ui.cmdline.clear`, `ui.cmdline.lines`, `ui.defaulttemplate.choose`, `ui.defaulttemplate.clear`, `ui.dialog.about`, `ui.dialog.blocks`
- `ui.dialog.commands`, `ui.dialog.dsettings`, `ui.dialog.language`, `ui.dialog.layers`, `ui.dialog.parameters`, `ui.dialog.qselect`
- `ui.dock`, `ui.dock.reset`, `ui.hidepalettes`, `ui.language`, `ui.newtemplate`, `ui.noop`
- `ui.open`, `ui.panel.layers`, `ui.panel.leaderproperties`, `ui.panel.properties`, `ui.panel.quickcalc`, `ui.quit`
- `ui.resetpalettes`, `ui.sample`, `ui.saveas`, `ui.saveformat`, `ui.saveformat.dwg`, `ui.saveformat.dxf`
- `ui.saveversion`, `ui.saveversion.2000`, `ui.saveversion.2004`, `ui.saveversion.2007`, `ui.saveversion.2010`, `ui.saveversion.2013`
- `ui.saveversion.2018`, `ui.spacemouse`, `ui.spacemouse.calibrate`, `ui.spacemouse.navigate`, `ui.start`, `ui.theme`
- `ui.theme.dark`, `ui.theme.light`, `ui.theme.system`, `ui.toggle.cmdline`, `ui.toggle.filetabs`, `ui.toggle.history`
- `ui.toggle.menubar`, `ui.toggle.quickcalc`, `ui.toggle.ribbon`, `ui.toggle.statusbar`, `ui.toggle.systemcursor`, `ui.toggle.toolbar`
- `ui.toggle.toolsets`, `ui.toggle.ucsicon`, `ui.toggle.viewcube`, `ui.toggle.viewcube_model`, `ui.trackpad.orbit`, `ui.trackpad.pan`
- `ui.trackpad.toggle`

## Archivos, scripts o código (46)

- `-plottermanager`, `-xref`, `aliasedit`, `appload`, `attach`, `bclose`
- `bsave`, `bsaveas`, `close`, `closeall`, `compare`, `compare.next`
- `compare.previous`, `compareclose`, `dataextraction`, `datalink`, `datalinkupdate`, `document.bytes`
- `drawingrecovery`, `eattext`, `export`, `exportpdf`, `import`, `lisp`
- `open`, `pdfbook`, `plot`, `plottermanager`, `plotwindow`, `preview`
- `publish`, `qsave`, `recover`, `refclose`, `refedit`, `refset`
- `reinit`, `saveas`, `script`, `share`, `stylesmanager`, `wblock`
- `xattach`, `xbind`, `xopen`, `xref`

## Fixture o contrato de parámetros (15)

- `-group`, `array`, `arrayclose`, `arrayedit`, `attdisp`, `attsync`
- `battman`, `burst`, `cal`, `erase.selection`, `laydel`, `laymrg`
- `pickstyle`, `plotstyle`, `purge`

## Interacción de comando (14)

- `bedit`, `grip`, `grip.mirror`, `grip.move`, `grip.option`, `grip.rotate`
- `grip.scale`, `grip.stretch`, `plane.pick`, `ucs.2point`, `ucs.3point`, `ucs.face`
- `ucs.object`, `ucs.zobject`

## Portapapeles local (6)

- `copybase`, `copyclip`, `cutclip`, `pasteblock`, `pasteclip`, `pasteorig`

## Preferencias de perfil (3)

- `options`, `setvar`, `sysvars`

Los casos de bloques dinámicos usan el DXF sintético Door de las pruebas de IO. Los ensayos de GUI deben usar un perfil, un runtime y un dibujo desechables. Para archivos y scripts se requieren fixtures sintéticos y directorios temporales. Las pruebas de portapapeles y preferencias requieren una sesión aislada para evitar modificar el entorno de la persona que ejecuta la suite.
