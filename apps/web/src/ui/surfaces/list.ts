// THE LIST: the right pane's surfaces, in launcher order. Adding a surface is one line
// here: import its folder, whose index.ts calls `registerSurface`. Nothing else in the app
// lists surfaces.
//
// Only this file imports surface folders, so their registration order is this order.
//
// The order is the desktop's surface picker (crates/ui/src/shell.rs
// `render_surface_picker`: Browser, Terminal, Computer, Design, Simulators, Cloud desktop,
// Cloud browser, then the Git surfaces) with T3 Code's places for what the desktop's picker
// lacks (Files after Terminal, Side chat last). Each planned surface has a slot line:
// replace your slot line with your import(s) and leave the blank lines around it, so
// surfaces added in parallel touch different lines and merge without conflicts.

import { registered } from "./registered";

// In the Browser's place: the desktop's Browser start page lists these servers.
import "./servers";

import "./terminal";

import "./files";

import "./cloud-screen";

import "./sandbox";

import "./changes";

import "./pull-request";

import "./side-chat";

import "./subagent";

import "./overview";

export const SURFACES = registered();
