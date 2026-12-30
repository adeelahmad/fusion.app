// The games, in the order the page shows them. Another one is a file of its own (a `Game`) and a line here.
import type {Game} from './model';
import {connect} from './Connect';
import {line} from './Line';
import {odd} from './Odd';
import {swipe} from './Swipe';
import {who} from './Who';

export const GAMES: Game[] = [swipe, who, odd, connect, line];
